use std::io::Read;

use flate2::read::MultiGzDecoder;
use mongodb::bson::{self, Document, doc};
use serde_json::{Map, Value, json};
use url::Url;

pub(super) const MAX_WIRE_BYTES: usize = 10 * 1024 * 1024;
const MAX_DECODED_BYTES: usize = 16 * 1024 * 1024;
const MAX_EVENTS: usize = 10_000;
const MAX_DETAIL_BYTES: usize = 128 * 1024;
const MAX_BATCH_BYTES: usize = 24 * 1024 * 1024;

const SUMMARY_FIELDS: &[&str] = &[
    "method", "url", "status", "statusCode", "duration", "durationMs", "resourceType",
    "transport", "applicationProtocol", "operationName", "operationType", "connectionId",
    "streamId", "direction", "opcode", "size", "eventName", "messageId", "topic", "qos",
    "level", "message", "targetLabel", "selector", "type", "failed",
];

pub(super) struct Batch {
    pub events: Vec<Document>,
    pub details: Vec<Document>,
    /// The recording's length as the extension measured it, when it said so.
    pub duration_ms: Option<i32>,
}

pub(super) fn decode(report: &str, encoding: &str, bytes: Vec<u8>) -> Option<Batch> {
    let decoded = match encoding {
        "gzip" => {
            let mut decoded = Vec::new();
            MultiGzDecoder::new(bytes.as_slice()).take((MAX_DECODED_BYTES + 1) as u64)
                .read_to_end(&mut decoded).ok()?;
            if decoded.len() > MAX_DECODED_BYTES { return None; }
            drop(bytes); // the compressed copy is no longer needed
            decoded
        }
        "" | "identity" => bytes,
        _ => return None,
    };
    let payload: Value = serde_json::from_slice(&decoded).ok()?;
    // Free the raw JSON before building the batch, so it, the Value tree and the BSON documents are not all held
    // at once (up to 16 MiB each).
    drop(decoded);
    let payload = payload.as_object()?;
    let duration_ms = payload.get("durationMs").and_then(Value::as_i64)
        .filter(|ms| (1..=86_400_000).contains(ms)).and_then(|ms| i32::try_from(ms).ok());
    let mut batch = Batch { events: Vec::new(), details: Vec::new(), duration_ms };
    let mut remaining = MAX_BATCH_BYTES;
    // A malformed event is skipped rather than failing the whole report; the rest of its timeline stays useful.
    if let Some(events) = payload.get("events") {
        for event in events.as_array()? {
            if batch.events.len() >= MAX_EVENTS { break; }
            if let Some(event) = event.as_object() {
                let _ = push_event(&mut batch, &mut remaining, report, event, None);
            }
        }
    } else {
        let mut recognized = false;
        for (key, category) in [("actions", "action"), ("logs", "console"), ("networkRequests", "network")] {
            if let Some(events) = payload.get(key) {
                recognized = true;
                for event in events.as_array()? {
                    if batch.events.len() >= MAX_EVENTS { break; }
                    if let Some(event) = event.as_object() {
                        let _ = push_event(&mut batch, &mut remaining, report, event, Some(category));
                    }
                }
            }
        }
        if !recognized { return None; }
    }
    Some(batch)
}

/// What a reader wants first, worked out once at ingest from the event summaries (already scrubbed): how many
/// console errors and failed requests there were, the first of each, a failed test step, and the last action
/// before the first problem. No guessing: only what the recording shows.
pub(super) fn summarize(events: &[Document]) -> Document {
    let empty = Document::new();
    let pointer = |event: &Document| doc! {
        "eventId": event.get_str("_id").unwrap_or_default(), "offsetMs": event.get_i32("offsetMs").unwrap_or_default(),
    };
    let text = |data: &Document, key: &str| data.get_str(key).ok().map(|value| value.chars().take(300).collect::<String>());
    let (mut console_errors, mut failed_requests) = (0_i32, 0_i32);
    let (mut first_error, mut failed_step) = (None::<Document>, None::<Document>);
    let mut failures = Vec::new();
    let mut first_problem_at: Option<i32> = None;
    for event in events {
        let data = event.get_document("data").unwrap_or(&empty);
        let status = number(data, "status").or_else(|| number(data, "statusCode"));
        let mut found = pointer(event);
        match event.get_str("category").unwrap_or_default() {
            "console" if data.get_str("level") == Ok("error") => {
                console_errors += 1;
                if let Some(message) = text(data, "message") { found.insert("message", message); }
                if first_error.as_ref().is_none_or(|first| first.get_i32("offsetMs").unwrap_or_default() > found.get_i32("offsetMs").unwrap_or_default()) {
                    first_error = Some(found.clone());
                }
            }
            "network" if data.get_bool("failed") == Ok(true) || status.is_some_and(|status| status >= 400) => {
                failed_requests += 1;
                for key in ["method", "url"] {
                    if let Some(value) = text(data, key) { found.insert(key, value); }
                }
                if let Some(status) = status { found.insert("status", status); }
                failures.push(found.clone());
            }
            "action" if failed(data) => {
                if let Some(label) = text(data, "targetLabel") { found.insert("label", label); }
                if let Some(message) = text(data, "message") { found.insert("message", message); }
                // A test step fails along with every step around it, and the innermost one starts last.
                if failed_step.as_ref().is_none_or(|step| step.get_i32("offsetMs").unwrap_or_default() <= found.get_i32("offsetMs").unwrap_or_default()) {
                    failed_step = Some(found);
                }
                continue;
            }
            _ => continue,
        }
        let at = found.get_i32("offsetMs").unwrap_or_default();
        first_problem_at = Some(first_problem_at.map_or(at, |first| first.min(at)));
    }
    if let Some(at) = failed_step.as_ref().and_then(|step| step.get_i32("offsetMs").ok()) {
        first_problem_at = Some(first_problem_at.map_or(at, |first| first.min(at)));
    }
    failures.sort_by_key(|failure| failure.get_i32("offsetMs").unwrap_or_default());
    failures.truncate(5);
    // The action that most likely triggered it: the latest one that is not itself the failure.
    let last_action = first_problem_at.and_then(|problem| events.iter()
        .filter(|event| event.get_str("category") == Ok("action"))
        .filter(|event| !event.get_document("data").is_ok_and(failed))
        .filter(|event| event.get_i32("offsetMs").is_ok_and(|at| at <= problem))
        .max_by_key(|event| event.get_i32("offsetMs").unwrap_or_default()))
        .map(|event| {
            let mut found = pointer(event);
            let data = event.get_document("data").unwrap_or(&empty);
            if let Some(label) = text(data, "targetLabel").or_else(|| text(data, "selector")) { found.insert("label", label); }
            found
        });
    doc! {
        "consoleErrors": console_errors, "firstError": first_error,
        "failedRequests": failed_requests, "failures": failures,
        "failedStep": failed_step, "lastAction": last_action,
    }
}

/// A failed action: a test step that says so, or (from older reporters) one that carries an error message.
fn failed(data: &Document) -> bool {
    data.get_bool("failed").unwrap_or_else(|_| data.contains_key("message"))
}

fn number(data: &Document, key: &str) -> Option<i64> {
    match data.get(key)? {
        bson::Bson::Int32(value) => Some(i64::from(*value)),
        bson::Bson::Int64(value) => Some(*value),
        bson::Bson::Double(value) => Some(*value as i64),
        _ => None,
    }
}

fn push_event(
    batch: &mut Batch,
    remaining: &mut usize,
    report: &str,
    event: &Map<String, Value>,
    legacy_category: Option<&str>,
) -> Option<()> {
    if batch.events.len() >= MAX_EVENTS { return None; }
    let category = legacy_category.or_else(|| event.get("category").and_then(Value::as_str))?;
    if !matches!(category, "action" | "console" | "network") { return None; }
    let default_kind = match category {
        "action" => "action.observation",
        "console" => "console.log",
        "network" if legacy_category.is_some() => "http.request",
        _ => "network.observation",
    };
    let kind = event.get("kind").and_then(Value::as_str)
        .filter(|kind| kind.len() <= 64 && kind.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
        }) && !kind.is_empty()).unwrap_or(default_kind);
    let offset = event.get("offsetMs").or_else(|| event.get("offset")).and_then(Value::as_f64)
        .unwrap_or_default().clamp(0.0, f64::from(i32::MAX)).round() as i32;
    let version = event.get("schemaVersion").and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok()).filter(|value| *value > 0).unwrap_or(1);
    let data = event.get("data").and_then(Value::as_object).unwrap_or(event);
    let mut summary: Map<_, _> = SUMMARY_FIELDS.iter().filter_map(|key| {
        let value = data.get(*key)?;
        if value.is_array() || value.is_object() { return None; }
        Some(((*key).to_owned(), scrub(value, key, 0)))
    }).collect();
    if legacy_category == Some("action") {
        if let Some(target) = event.get("target").filter(|value| value.is_string()) {
            summary.insert("targetLabel".to_owned(), scrub(target, "targetLabel", 0));
        }
    }
    let summary = bson::to_document(&summary).ok()?;
    let id = format!("{report}:{:08}", batch.events.len());
    batch.events.push(doc! {
        "_id": &id, "reportId": report, "category": category, "kind": kind,
        "offsetMs": offset, "schemaVersion": version, "data": summary,
    });
    if category == "network" {
        let mut details = if legacy_category.is_some() { legacy_detail(event) } else {
            event.get("details").filter(|value| value.is_object()).cloned().unwrap_or_else(|| json!({}))
        };
        if let Some(request) = details.get_mut("request").and_then(Value::as_object_mut) {
            add_url_fields(request);
        }
        let detail = scrub(&details, "", 0);
        let size = serde_json::to_vec(&detail).ok()?.len();
        let detail = if size <= MAX_DETAIL_BYTES && size <= *remaining {
            *remaining -= size;
            bson::to_document(&detail).ok()?
        } else {
            doc! { "state": "omitted", "reason": "size_limit" }
        };
        batch.details.push(doc! { "_id": id, "reportId": report, "detail": detail });
    }
    Some(())
}

fn legacy_detail(event: &Map<String, Value>) -> Value {
    json!({
        "request": {
            "method": event.get("method"),
            "url": event.get("url"),
            "headers": event.get("requestHeaders"),
            "body": legacy_body(event.get("requestBody")),
        },
        "response": {
            "status": event.get("status"),
            "headers": event.get("responseHeaders"),
            "body": legacy_body(event.get("responseBody")),
        },
        "timing": { "durationMs": event.get("duration") },
    })
}

fn add_url_fields(request: &mut Map<String, Value>) {
    let Some(url) = request.get("url").and_then(Value::as_str).and_then(safe_url) else {
        return;
    };
    request.entry("path").or_insert_with(|| json!(url.path()));
    request.entry("query").or_insert_with(|| {
        let query: Vec<_> = url.query_pairs()
            .map(|(name, value)| json!({ "name": name, "value": value })).collect();
        json!(query)
    });
}

fn legacy_body(body: Option<&Value>) -> Value {
    match body.filter(|value| !value.is_null()) {
        Some(Value::String(text)) => match serde_json::from_str::<Value>(text) {
            Ok(value @ (Value::Object(_) | Value::Array(_))) => json!({ "state": "captured", "value": value }),
            _ => json!({ "state": "omitted", "reason": "opaque_legacy_payload" }),
        },
        Some(value) => json!({ "state": "captured", "value": value }),
        None => json!({ "state": "unavailable" }),
    }
}

fn scrub(value: &Value, key: &str, depth: usize) -> Value {
    if sensitive(key) { return json!("[REDACTED]"); }
    if depth == 16 { return json!("[OMITTED]"); }
    match value {
        Value::Object(fields) => {
            let redact_pair = fields.get("name").or_else(|| fields.get("key"))
                .and_then(Value::as_str).is_some_and(sensitive);
            Value::Object(fields.iter().map(|(key, value)| {
                let value = if redact_pair && key == "value" {
                    json!("[REDACTED]")
                } else {
                    scrub(value, key, depth + 1)
                };
                (key.clone(), value)
            }).collect())
        }
        Value::Array(items) => {
            if items.len() == 2 && items[0].as_str().is_some_and(sensitive) {
                return json!([items[0], "[REDACTED]"]);
            }
            Value::Array(items.iter().map(|item| scrub(item, key, depth + 1)).collect())
        }
        Value::String(text) if key.eq_ignore_ascii_case("url") || key.eq_ignore_ascii_case("location") => {
            safe_url(text).map(|url| Value::String(url.into())).unwrap_or(Value::Null)
        }
        Value::String(_) if key.eq_ignore_ascii_case("body") => scrub(&legacy_body(Some(value)), "", depth + 1),
        Value::String(text) => Value::String(scrub_text(&text.chars().take(4096).collect::<String>())),
        _ => value.clone(),
    }
}

fn safe_url(input: &str) -> Option<Url> {
    if input.len() > 8192 { return None; }
    let mut url = Url::parse(input).ok()?;
    if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") { return None; }
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    url.set_fragment(None);
    if url.query().is_some() {
        let query: Vec<_> = url.query_pairs().map(|(key, value)| {
            let value = if sensitive_param(&key) { "[REDACTED]".to_owned() } else { value.into_owned() };
            (key.into_owned(), value)
        }).collect();
        url.query_pairs_mut().clear().extend_pairs(query);
    }
    Some(url)
}

fn sensitive(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace(['-', '_', ' ', '.'], "");
    matches!(key.as_str(), "auth" | "session" | "sid" | "otp" | "pin" | "jwt" | "sig" | "passcode")
        || [
            "authorization", "cookie", "password", "passwd", "token", "secret", "apikey", "credential",
            "sessionid", "signature", "accesskey", "privatekey", "clientsecret",
        ].iter().any(|needle| key.contains(*needle))
}

/// A query or form parameter to hide. Adds `code` (OAuth authorization codes) to the sensitive keys; JSON bodies
/// keep `code`, where it is usually an error code worth seeing.
fn sensitive_param(key: &str) -> bool {
    sensitive(key) || key.eq_ignore_ascii_case("code")
}

/// A JSON Web Token: three base64url parts, the first starting with `eyJ` (`{"`).
fn looks_like_jwt(word: &str) -> bool {
    let parts: Vec<&str> = word.split('.').collect();
    parts.len() == 3 && parts[0].starts_with("eyJ") && parts.iter().all(|part| {
        part.len() >= 4 && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'='))
    })
}

/// Removes credentials that sit inside free text: JWTs, `Bearer`/`Basic` values, and `key=value` or `key: value`
/// pairs with a sensitive key (form bodies, log lines, query strings).
fn scrub_text(text: &str) -> String {
    let mut out = Vec::new();
    let mut redact_next = false;
    for word in text.split(' ') {
        if redact_next && !word.is_empty() {
            out.push("[REDACTED]".to_owned());
            redact_next = false;
            continue;
        }
        let bare = word.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | '(' | ')'));
        if bare.eq_ignore_ascii_case("bearer") || bare.eq_ignore_ascii_case("basic") {
            redact_next = true;
            out.push(word.to_owned());
            continue;
        }
        if looks_like_jwt(bare) {
            out.push(word.replace(bare, "[REDACTED]"));
            continue;
        }
        let pairs: Vec<String> = word.split('&').map(|pair| {
            match pair.find(['=', ':']) {
                Some(at) if sensitive_param(pair[..at].trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_'))
                    && at + 1 < pair.len() => format!("{}[REDACTED]", &pair[..=at]),
                _ => pair.to_owned(),
            }
        }).collect();
        out.push(pairs.join("&"));
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::{decode, scrub, scrub_text, summarize};
    use mongodb::bson::doc;
    use serde_json::json;

    #[test]
    fn summarizes_what_went_wrong_and_what_came_just_before() {
        let batch = decode("r1", "identity", br#"{"events":[
            {"category":"action","offsetMs":100,"data":{"targetLabel":"button"}},
            {"category":"action","offsetMs":900,"data":{"targetLabel":"Save"}},
            {"category":"network","offsetMs":1000,"data":{"method":"POST","url":"https://app.test/api/orders?token=abc","status":500}},
            {"category":"network","offsetMs":1100,"data":{"method":"GET","url":"https://app.test/api/ok","status":200}},
            {"category":"console","offsetMs":1200,"data":{"level":"error","message":"Bearer abc.def failed"}},
            {"category":"network","offsetMs":1300,"data":{"url":"https://cdn.test/x.js","failed":true}},
            {"category":"console","offsetMs":1400,"data":{"level":"error","message":"second"}},
            {"category":"action","offsetMs":2000,"data":{"targetLabel":"later"}}
        ]}"#.to_vec()).unwrap();
        let summary = summarize(&batch.events);
        assert_eq!(summary.get_i32("consoleErrors"), Ok(2));
        assert_eq!(summary.get_i32("failedRequests"), Ok(2));
        // Text was already scrubbed on the way in, so the summary repeats no secrets.
        assert_eq!(summary.get_document("firstError").unwrap(), &doc! { "eventId": "r1:00000004", "offsetMs": 1200, "message": "Bearer [REDACTED] failed" });
        let failures = summary.get_array("failures").unwrap();
        assert_eq!(failures.len(), 2);
        assert_eq!(failures[0].as_document().unwrap(), &doc! {
            "eventId": "r1:00000002", "offsetMs": 1000, "method": "POST", "url": "https://app.test/api/orders?token=%5BREDACTED%5D", "status": 500_i64,
        });
        assert_eq!(summary.get_document("lastAction").unwrap(), &doc! { "eventId": "r1:00000001", "offsetMs": 900, "label": "Save" });
        assert!(summary.get("failedStep").unwrap().as_null().is_some());
    }

    #[test]
    fn a_failed_test_step_counts_as_the_problem() {
        // Playwright reports the failure on the step and on every step around it; the innermost one starts last.
        let batch = decode("r1", "identity", br#"{"events":[
            {"category":"action","offsetMs":5,"data":{"targetLabel":"Save the form","message":"Expected: Saved","failed":true}},
            {"category":"action","offsetMs":10,"data":{"targetLabel":"fill Name","failed":false}},
            {"category":"action","offsetMs":20,"data":{"targetLabel":"expect toHaveText","message":"Expected: Saved","failed":true}}
        ]}"#.to_vec()).unwrap();
        let summary = summarize(&batch.events);
        assert_eq!(summary.get_document("failedStep").unwrap(), &doc! {
            "eventId": "r1:00000002", "offsetMs": 20, "label": "expect toHaveText", "message": "Expected: Saved",
        });
        assert_eq!(summary.get_document("lastAction").unwrap().get_str("label"), Ok("fill Name"));
    }

    #[test]
    fn a_clean_recording_has_nothing_to_point_at() {
        let batch = decode("r1", "identity", br#"{"events":[{"category":"action","offsetMs":10,"data":{"targetLabel":"a"}}]}"#.to_vec()).unwrap();
        let summary = summarize(&batch.events);
        assert_eq!(summary.get_i32("consoleErrors"), Ok(0));
        assert!(summary.get("lastAction").unwrap().as_null().is_some());
    }

    #[test]
    fn scrubs_credentials_inside_text() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl";
        assert_eq!(scrub_text(&format!("token {jwt} ok")), "token [REDACTED] ok");
        assert_eq!(scrub_text("Authorization: Bearer abc.def"), "Authorization: Bearer [REDACTED]");
        assert_eq!(scrub_text("user=ana&password=hunter2&otp=123456"), "user=ana&password=[REDACTED]&otp=[REDACTED]");
        assert_eq!(scrub_text("plain words stay"), "plain words stay");
    }

    #[test]
    fn redacts_more_sensitive_keys_and_signed_urls() {
        let value = json!({ "sid": "a", "X-Amz-Signature": "b", "access_key": "c", "private_key": "d", "name": "e", "code": "NOT_FOUND" });
        assert_eq!(scrub(&value, "", 0), json!({
            "sid": "[REDACTED]", "X-Amz-Signature": "[REDACTED]", "access_key": "[REDACTED]", "private_key": "[REDACTED]", "name": "e",
            "code": "NOT_FOUND",
        }));
        let url = scrub(&json!("https://bucket.test/o?X-Amz-Credential=k&X-Amz-Signature=s&code=oauth&part=1"), "url", 0);
        assert_eq!(url, json!("https://bucket.test/o?X-Amz-Credential=%5BREDACTED%5D&X-Amz-Signature=%5BREDACTED%5D&code=%5BREDACTED%5D&part=1"));
    }

    #[test]
    fn a_malformed_event_does_not_drop_the_report() {
        let batch = decode("r1", "identity", br#"{"events":[{"category":"nope"},7,{"category":"console","data":{"message":"kept"}}]}"#.to_vec()).unwrap();
        assert_eq!(batch.events.len(), 1);
    }

    fn duration(payload: &str) -> Option<i32> {
        decode("r1", "identity", payload.as_bytes().to_vec()).and_then(|batch| batch.duration_ms)
    }

    #[test]
    fn reads_the_recording_length_the_extension_measured() {
        assert_eq!(duration(r#"{"events":[],"durationMs":59873}"#), Some(59873));
        assert_eq!(duration(r#"{"events":[]}"#), None);
        assert_eq!(duration(r#"{"events":[],"durationMs":-5}"#), None);
        assert_eq!(duration(r#"{"events":[],"durationMs":"60000"}"#), None);
    }
}
