//! Reproductions: the API calls one user action made, saved so the desktop app can replay them.
//! The server stores the steps as an opaque JSON string and never runs them; the desktop app does.

use axum::{Json, Router, extract::{Path, State}, http::StatusCode, routing::get};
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
    json!({
        "id": reproduction.get_str("_id").ok(), "name": reproduction.get_str("name").ok(),
        "reportId": reproduction.get_str("reportId").ok(), "action": reproduction.get_str("action").ok(),
        "stepCount": decode(reproduction, "stepsJson").as_array().map_or(0, Vec::len),
        "createdAt": date(reproduction, "createdAt"),
    })
}

fn detail(reproduction: &Document) -> Value {
    let mut value = summary(reproduction);
    value["targetOrigin"] = json!(reproduction.get_str("targetOrigin").unwrap_or_default());
    value["steps"] = decode(reproduction, "stepsJson");
    value["headers"] = decode(reproduction, "headersJson");
    value
}

async fn list(State(state): State<AppState>, session: Session) -> Result<Json<Value>, ApiError> {
    let workspace = active_workspace(&state.db, &session).await?;
    let items: Vec<Document> = state.db.collection::<Document>("reproductions").find(doc! { "workspaceId": workspace })
        .sort(doc! { "createdAt": -1, "_id": 1 }).await?.try_collect().await?;
    Ok(Json(json!({ "items": items.iter().map(summary).collect::<Vec<_>>() })))
}

async fn create(State(state): State<AppState>, session: Session, Json(input): Json<CreateInput>) -> Result<(StatusCode, Json<Value>), ApiError> {
    let workspace = active_workspace(&state.db, &session).await?;
    if input.steps.is_empty() {
        return Err(ApiError::invalid("There are no API calls to reproduce."));
    }
    let report = state.db.collection::<Document>("reports")
        .find_one(doc! { "_id": &input.report_id, "workspaceId": workspace, "deletedAt": null }).await?;
    if report.is_none() {
        return Err(ApiError::invalid("That report does not exist in this workspace."));
    }
    let reproduction = doc! {
        "_id": ObjectId::new().to_hex(), "workspaceId": workspace, "name": clean_name(&input.name)?,
        "reportId": &input.report_id, "action": input.action.unwrap_or_default().chars().take(200).collect::<String>(),
        "stepsJson": encode(&input.steps, MAX_STEPS, "Too many API calls to reproduce.")?,
        "headersJson": encode(&input.headers.unwrap_or_default(), 30, "Too many header overrides.")?,
        "targetOrigin": clean_origin(input.target_origin)?,
        "createdBy": &session.user_id, "createdAt": DateTime::now(),
    };
    state.db.collection::<Document>("reproductions").insert_one(&reproduction).await?;
    Ok((StatusCode::CREATED, Json(detail(&reproduction))))
}

async fn find(db: &Database, workspace: &str, id: &str) -> Result<Document, ApiError> {
    db.collection::<Document>("reproductions").find_one(doc! { "_id": id, "workspaceId": workspace }).await?.ok_or(ApiError::NOT_FOUND)
}

async fn read(State(state): State<AppState>, session: Session, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let workspace = active_workspace(&state.db, &session).await?;
    Ok(Json(detail(&find(&state.db, workspace, &id).await?)))
}

/// The creator, and workspace owners and admins, may change or delete a reproduction.
async fn manageable(db: &Database, session: &Session, id: &str) -> Result<Document, ApiError> {
    let workspace = active_workspace(db, session).await?;
    let reproduction = find(db, workspace, id).await?;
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
    }
    if input.target_origin.is_some() { changes.insert("targetOrigin", clean_origin(input.target_origin)?); }
    if let Some(headers) = &input.headers { changes.insert("headersJson", encode(headers, 30, "Too many header overrides.")?); }
    if !changes.is_empty() {
        state.db.collection::<Document>("reproductions").update_one(doc! { "_id": &id }, doc! { "$set": changes }).await?;
    }
    let workspace = active_workspace(&state.db, &session).await?;
    Ok(Json(detail(&find(&state.db, workspace, &id).await?)))
}

async fn remove(State(state): State<AppState>, session: Session, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    manageable(&state.db, &session, &id).await?;
    state.db.collection::<Document>("reproductions").delete_one(doc! { "_id": &id }).await?;
    Ok(StatusCode::NO_CONTENT)
}
