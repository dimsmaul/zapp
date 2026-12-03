use axum::{Json, extract::State, http::{StatusCode, header}, response::IntoResponse};
use mongodb::bson::Document;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{model::{Credentials, Session}, repository, service};
use crate::{adapter::http::{ApiError, AppState}, feature::sso::PASSWORD_SIGN_IN_DISABLED};

pub(super) async fn register(State(state): State<AppState>, Json(input): Json<Credentials>) -> Result<impl IntoResponse, ApiError> {
    if state.sso.is_some() { return Err(PASSWORD_SIGN_IN_DISABLED); }
    Ok((StatusCode::CREATED, [(header::CACHE_CONTROL, "no-store")], Json(service::identify(&state.db, input, true).await?)))
}

pub(super) async fn login(State(state): State<AppState>, Json(input): Json<Credentials>) -> Result<impl IntoResponse, ApiError> {
    if state.sso.is_some() { return Err(PASSWORD_SIGN_IN_DISABLED); }
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(service::identify(&state.db, input, false).await?)))
}

pub(super) async fn extension_session(State(state): State<AppState>, session: Session) -> Result<impl IntoResponse, ApiError> {
    Ok((StatusCode::CREATED, [(header::CACHE_CONTROL, "no-store")], Json(service::derive_session(&state.db, &session).await?)))
}

/// Public. Lets the extension find the website that serves the sign-in page for this server, and the web app
/// know whether to show the password form or the SSO button.
pub(super) async fn config(State(state): State<AppState>) -> impl IntoResponse {
    use crate::feature::sso::Sso;
    let (sso, kratos) = match state.sso.as_deref() {
        Some(Sso::Oidc(oidc)) => (json!({ "name": oidc.config.name }), Value::Null),
        Some(Sso::Kratos(kratos)) => (Value::Null, json!({ "url": kratos.config.public_url })),
        None => (Value::Null, Value::Null),
    };
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({
        "webOrigin": state.web_origin, "auth": { "password": state.sso.is_none(), "sso": sso, "kratos": kratos },
    })))
}

pub(super) async fn logout(State(state): State<AppState>, session: Session) -> Result<StatusCode, ApiError> {
    repository::end_session(&state.db, &session).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn current(State(state): State<AppState>, session: Session) -> Result<impl IntoResponse, ApiError> {
    let user = repository::user_profile(&state.db, &session.user_id).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(json!({
        "user": service::profile(&user), "workspaceId": session.workspace_id,
    }))))
}

/// The colours a person can give their initial when they have no photo. The web app maps each to a shade.
const COLORS: &[&str] = &["slate", "red", "orange", "amber", "green", "teal", "blue", "violet", "pink"];

/// Each field is optional; an empty string clears it.
#[derive(Deserialize)]
pub(super) struct ProfileInput { name: Option<String>, color: Option<String>, avatar: Option<String> }

pub(super) async fn update_profile(State(state): State<AppState>, session: Session, Json(input): Json<ProfileInput>) -> Result<impl IntoResponse, ApiError> {
    let (mut set, mut unset) = (Document::new(), Document::new());
    let mut put = |field: &str, value: Option<String>| match value { Some(value) if value.is_empty() => { unset.insert(field, ""); } Some(value) => { set.insert(field, value); } None => {} };
    put("name", input.name.map(|name| name.trim().to_owned()));
    put("color", input.color);
    put("avatar", input.avatar);
    if set.get_str("name").is_ok_and(|name| name.chars().count() > 80) {
        return Err(ApiError::invalid("Use a name of at most 80 characters."));
    }
    if set.get_str("color").is_ok_and(|color| !COLORS.contains(&color)) {
        return Err(ApiError::invalid("Choose one of the listed colours."));
    }
    if set.get_str("avatar").is_ok_and(|avatar| !crate::feature::workspaces::icon::is_valid(avatar)) {
        return Err(ApiError::invalid("The photo must be a small WebP or PNG image."));
    }
    let mut update = Document::new();
    if !set.is_empty() { update.insert("$set", set); }
    if !unset.is_empty() { update.insert("$unset", unset); }
    if update.is_empty() {
        return Err(ApiError::invalid("Provide at least one profile field."));
    }
    repository::update_user(&state.db, &session.user_id, update).await?;
    let user = repository::user_profile(&state.db, &session.user_id).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(service::profile(&user))))
}
