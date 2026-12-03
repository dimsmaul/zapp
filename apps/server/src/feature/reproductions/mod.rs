//! Reproductions: the API calls one user action made, saved so the desktop app can replay them.
//! The server stores the steps as an opaque JSON string and never runs them; the desktop app does.

use axum::{Json, Router, extract::{Path, Query, State}, http::StatusCode, routing::get};
use futures_util::TryStreamExt;
use mongodb::{Database, bson::{DateTime, Document, doc, oid::ObjectId}};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    adapter::http::{ApiError, AppState},
    feature::{auth::Session, workspaces::{active_workspace, membership}},
};

const MAX_STEPS: usize = 100;
const MAX_JSON_BYTES: usize = 1024 * 1024;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/reproductions", get(list).post(create))
        .route("/api/v1/reproductions/{id}", get(read).patch(update).delete(remove))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateInput {
    name: String,
    report_id: String,
    /// What the user did, for example the clicked element. Shown in the list.
    action: Option<String>,
    steps: Vec<Value>,
    target_origin: Option<String>,
    headers: Option<Vec<Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateInput {
    name: Option<String>,
    steps: Option<Vec<Value>>,
    target_origin: Option<String>,
    headers: Option<Vec<Value>>,
}

fn clean_name(name: &str) -> Result<String, ApiError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(ApiError::invalid("Use a name of 1 to 80 characters."));
    }
    Ok(name.to_owned())
}

fn clean_origin(origin: Option<String>) -> Result<String, ApiError> {
    let origin = origin.unwrap_or_default().trim().trim_end_matches('/').to_owned();
    if origin.chars().count() > 300 || (!origin.is_empty() && !origin.starts_with("http://") && !origin.starts_with("https://")) {
        return Err(ApiError::invalid("The target must start with http:// or https://."));
    }
    Ok(origin)
}

/// Steps and header overrides are stored as JSON text; they must be a small list of objects.
fn encode(items: &[Value], max: usize, message: &'static str) -> Result<String, ApiError> {
    if items.len() > max || items.iter().any(|item| !item.is_object()) {
        return Err(ApiError::invalid(message));
    }
    let text = serde_json::to_string(items).map_err(|_| ApiError::invalid(message))?;
    if text.len() > MAX_JSON_BYTES {
        return Err(ApiError::invalid("This reproduction is too large to save."));
    }
    Ok(text)
}

fn decode(reproduction: &Document, field: &str) -> Value {
    reproduction.get_str(field).ok().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_else(|| json!([]))
}

fn date(reproduction: &Document, field: &str) -> Option<String> {
    reproduction.get_datetime(field).ok().and_then(|date| date.try_to_rfc3339_string().ok())
}

fn summary(reproduction: &Document) -> Value {
    // Stored since the list stopped loading the steps. Older reproductions count their steps on read.
    let steps = reproduction.get_i32("stepCount").map(i64::from)
        .unwrap_or_else(|_| decode(reproduction, "stepsJson").as_array().map_or(0, |steps| steps.len() as i64));
    json!({
        "id": reproduction.get_str("_id").ok(), "name": reproduction.get_str("name").ok(),
        "reportId": reproduction.get_str("reportId").ok(), "action": reproduction.get_str("action").ok(),
        "stepCount": steps, "createdAt": date(reproduction, "createdAt"),
    })
}

/// The reports among `ids` this user may open: not deleted, and for `restricted` ones only the reporter, the
/// people it was shared with, and workspace owners and admins. A reproduction is only as visible as its report,
/// because its steps and header overrides come from that report.
async fn visible_reports(db: &Database, session: &Session, workspace: &str, ids: Vec<&str>) -> Result<Vec<String>, ApiError> {
    let admin = matches!(membership(db, &session.user_id, workspace).await?.as_deref(), Some("owner" | "admin"));
    let mut filter = doc! { "_id": { "$in": ids }, "workspaceId": workspace, "deletedAt": null };
    if !admin {
        filter.insert("$or", vec![
            doc! { "visibility": { "$ne": "restricted" } },
            doc! { "reporterId": &session.user_id },
            doc! { "sharedWith": &session.user_id },
        ]);
    }
    let reports: Vec<Document> = db.collection::<Document>("reports").find(filter)
        .projection(doc! { "_id": 1 }).await?.try_collect().await?;
    Ok(reports.iter().filter_map(|report| report.get_str("_id").ok().map(str::to_owned)).collect())
}

fn step_count(steps: &[Value]) -> i32 {
    steps.len() as i32 // at most MAX_STEPS
}

fn detail(reproduction: &Document) -> Value {
    let mut value = summary(reproduction);
    value["targetOrigin"] = json!(reproduction.get_str("targetOrigin").unwrap_or_default());
    value["steps"] = decode(reproduction, "stepsJson");
    value["headers"] = decode(reproduction, "headersJson");
    value
}

#[derive(Deserialize)]
struct Page { limit: Option<u32>, cursor: Option<String> }

/// Newest first, a page at a time. Leaves out the steps and header overrides, and reproductions of reports the
/// caller may not open, so a page can hold fewer than `limit` items.
async fn list(State(state): State<AppState>, session: Session, Query(page): Query<Page>) -> Result<Json<Value>, ApiError> {
    let workspace = active_workspace(&state.db, &session).await?;
    let limit = i64::from(page.limit.unwrap_or(50).clamp(1, 100));
    let mut filter = doc! { "workspaceId": workspace };
    if let Some(cursor) = page.cursor.as_deref() {
        let invalid = || ApiError::invalid("Invalid reproduction cursor.");
        let (time, last) = cursor.split_once(':').ok_or_else(invalid)?;
        let time = DateTime::from_millis(time.parse().map_err(|_| invalid())?);
        if last.is_empty() || last.len() > 64 { return Err(invalid()); }
        filter.insert("$or", vec![
            doc! { "createdAt": { "$lt": time } },
            doc! { "createdAt": time, "_id": { "$gt": last } },
        ]);
    }
    let mut items: Vec<Document> = state.db.collection::<Document>("reproductions").find(filter)
        .projection(doc! { "stepsJson": 0, "headersJson": 0 })
        .sort(doc! { "createdAt": -1, "_id": 1 }).limit(limit + 1).await?.try_collect().await?;
    let more = items.len() > limit as usize;
    items.truncate(limit as usize);
    let next = items.last().filter(|_| more).and_then(|item| {
        Some(format!("{}:{}", item.get_datetime("createdAt").ok()?.timestamp_millis(), item.get_str("_id").ok()?))
    });
    let ids = items.iter().filter_map(|item| item.get_str("reportId").ok()).collect();
    let visible = visible_reports(&state.db, &session, workspace, ids).await?;
    let items: Vec<Value> = items.iter()
        .filter(|item| item.get_str("reportId").is_ok_and(|id| visible.iter().any(|visible| visible == id)))
        .map(summary).collect();
    Ok(Json(json!({ "items": items, "nextCursor": next })))
}

async fn create(State(state): State<AppState>, session: Session, Json(input): Json<CreateInput>) -> Result<(StatusCode, Json<Value>), ApiError> {
    let workspace = active_workspace(&state.db, &session).await?;
    if input.steps.is_empty() {
        return Err(ApiError::invalid("There are no API calls to reproduce."));
    }
    if visible_reports(&state.db, &session, workspace, vec![&input.report_id]).await?.is_empty() {
        return Err(ApiError::invalid("That report does not exist in this workspace."));
    }
    let reproduction = doc! {
        "_id": ObjectId::new().to_hex(), "workspaceId": workspace, "name": clean_name(&input.name)?,
        "reportId": &input.report_id, "action": input.action.unwrap_or_default().chars().take(200).collect::<String>(),
        "stepsJson": encode(&input.steps, MAX_STEPS, "Too many API calls to reproduce.")?,
        "stepCount": step_count(&input.steps),
        "headersJson": encode(&input.headers.unwrap_or_default(), 30, "Too many header overrides.")?,
        "targetOrigin": clean_origin(input.target_origin)?,
        "createdBy": &session.user_id, "createdAt": DateTime::now(),
    };
    state.db.collection::<Document>("reproductions").insert_one(&reproduction).await?;
    Ok((StatusCode::CREATED, Json(detail(&reproduction))))
}

/// The reproduction, if it is in the caller's workspace and the caller may open its report.
async fn find(db: &Database, session: &Session, workspace: &str, id: &str) -> Result<Document, ApiError> {
    let reproduction = db.collection::<Document>("reproductions").find_one(doc! { "_id": id, "workspaceId": workspace })
        .await?.ok_or(ApiError::NOT_FOUND)?;
    let report = reproduction.get_str("reportId").map_err(|_| ApiError::NOT_FOUND)?;
    if visible_reports(db, session, workspace, vec![report]).await?.is_empty() {
        return Err(ApiError::NOT_FOUND);
    }
    Ok(reproduction)
}

async fn read(State(state): State<AppState>, session: Session, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let workspace = active_workspace(&state.db, &session).await?;
    Ok(Json(detail(&find(&state.db, &session, workspace, &id).await?)))
}

/// The creator, and workspace owners and admins, may change or delete a reproduction.
async fn manageable(db: &Database, session: &Session, id: &str) -> Result<Document, ApiError> {
    let workspace = active_workspace(db, session).await?;
    let reproduction = find(db, session, workspace, id).await?;
    let admin = matches!(membership(db, &session.user_id, workspace).await?.as_deref(), Some("owner" | "admin"));
    if !admin && reproduction.get_str("createdBy") != Ok(session.user_id.as_str()) {
        return Err(ApiError::FORBIDDEN);
    }
    Ok(reproduction)
}

async fn update(State(state): State<AppState>, session: Session, Path(id): Path<String>, Json(input): Json<UpdateInput>) -> Result<Json<Value>, ApiError> {
    manageable(&state.db, &session, &id).await?;
    let mut changes = Document::new();
    if let Some(name) = &input.name { changes.insert("name", clean_name(name)?); }
    if let Some(steps) = &input.steps {
        if steps.is_empty() { return Err(ApiError::invalid("There are no API calls to reproduce.")); }
        changes.insert("stepsJson", encode(steps, MAX_STEPS, "Too many API calls to reproduce.")?);
        changes.insert("stepCount", step_count(steps));
    }
    if input.target_origin.is_some() { changes.insert("targetOrigin", clean_origin(input.target_origin)?); }
    if let Some(headers) = &input.headers { changes.insert("headersJson", encode(headers, 30, "Too many header overrides.")?); }
    if !changes.is_empty() {
        state.db.collection::<Document>("reproductions").update_one(doc! { "_id": &id }, doc! { "$set": changes }).await?;
    }
    let workspace = active_workspace(&state.db, &session).await?;
    Ok(Json(detail(&find(&state.db, &session, workspace, &id).await?)))
}

async fn remove(State(state): State<AppState>, session: Session, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    manageable(&state.db, &session, &id).await?;
    state.db.collection::<Document>("reproductions").delete_one(doc! { "_id": &id }).await?;
    Ok(StatusCode::NO_CONTENT)
}
