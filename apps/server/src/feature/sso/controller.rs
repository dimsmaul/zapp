use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use mongodb::bson::{DateTime, Document, doc};
use serde::Deserialize;
use url::Url;

use super::{
    Oidc, Sso,
    account::{AccountError, sign_in},
    token::{TokenError, pkce_challenge, safe_return, verify_id_token},
};
use crate::{
    adapter::http::{ApiError, AppState},
    feature::{auth::start_session, capture::{credential_hash, new_secret}},
};

const INVALID_CODE: ApiError = ApiError(StatusCode::BAD_REQUEST, "INVALID_CODE", "This sign-in link has expired. Sign in again.");

fn after(millis: i64) -> DateTime {
    DateTime::from_millis(DateTime::now().timestamp_millis() + millis)
}

fn redirect(location: &str) -> Response {
    (StatusCode::FOUND, [(header::LOCATION, location), (header::CACHE_CONTROL, "no-store")]).into_response()
}

/// Back to the web app's sign-in page with an error code it knows how to explain. Causes are logged, never put
/// in the URL.
fn failed(state: &AppState, code: &str) -> Response {
    redirect(&format!("{}/login?error={code}", state.web_origin))
}

fn enabled(state: &AppState) -> Result<&Oidc, ApiError> {
    match state.sso.as_deref() {
        Some(Sso::Oidc(oidc)) => Ok(oidc),
        _ => Err(ApiError::NOT_FOUND),
    }
}

fn redirect_uri(state: &AppState) -> String {
    format!("{}/api/v1/auth/sso/callback", state.web_origin)
}

/// Binds a sign-in to the browser that started it (RFC 6749 §10.12). The callback and the exchange both require
/// it, so a callback or exchange link made by someone else cannot sign this browser into their account. It goes
/// only to the SSO routes, and SameSite=Lax still sends it on the provider's redirect back.
const BROWSER_COOKIE: &str = "zapp_sso";

fn browser_cookie(state: &AppState, value: &str, max_age: u32) -> String {
    let secure = if state.web_origin.starts_with("https://") { "; Secure" } else { "" };
    format!("{BROWSER_COOKIE}={value}; Path=/api/v1/auth/sso; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}")
}

fn browser(headers: &HeaderMap) -> Option<&str> {
    headers.get_all(header::COOKIE).iter().filter_map(|value| value.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .find_map(|cookie| cookie.trim().strip_prefix(BROWSER_COOKIE)?.strip_prefix('='))
        .filter(|value| !value.is_empty() && value.len() <= 128)
}

#[derive(Deserialize)]
pub(super) struct StartQuery {
    #[serde(rename = "return")]
    back: Option<String>,
}

/// Sends the browser to the provider. The state, nonce and PKCE verifier stay here for ten minutes.
pub(super) async fn start(State(state): State<AppState>, Query(query): Query<StartQuery>) -> Result<Response, ApiError> {
    let sso = enabled(&state)?;
    let discovery = match sso.provider.discovery(&sso.config).await {
        Ok(discovery) => discovery,
        Err(error) => {
            eprintln!("SSO start failed: {error}");
            return Ok(failed(&state, "sso_failed"));
        }
    };
    let secret = || new_secret("").map_err(|_| ApiError::INTERNAL);
    let (login, nonce, verifier) = (secret()?, secret()?, secret()?);
    state.db.collection::<Document>("sso_logins").insert_one(doc! {
        "_id": credential_hash(&login), "nonce": &nonce, "verifier": &verifier,
        "return": safe_return(query.back.as_deref()), "expiresAt": after(600_000),
    }).await?;
    let mut authorize = Url::parse(&discovery.authorization_endpoint).map_err(|_| ApiError::INTERNAL)?;
    authorize.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &sso.config.client_id)
        .append_pair("redirect_uri", &redirect_uri(&state))
        .append_pair("scope", &sso.config.scopes)
        .append_pair("state", &login)
        .append_pair("nonce", &nonce)
        .append_pair("code_challenge", &pkce_challenge(&verifier))
        .append_pair("code_challenge_method", "S256");
    let mut response = redirect(authorize.as_str());
    let cookie = browser_cookie(&state, &login, 600).parse().map_err(|_| ApiError::INTERNAL)?;
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(response)
}

#[derive(Deserialize)]
pub(super) struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// The provider sends the browser back here. Each state works once; on success the browser goes to the web app with
/// a one-time code (60 seconds) that it trades for a session, so no session token ever appears in a URL.
pub(super) async fn callback(State(state): State<AppState>, headers: HeaderMap, Query(query): Query<CallbackQuery>) -> Result<Response, ApiError> {
    let sso = enabled(&state)?;
    // Only the browser that started this sign-in may finish it. A mismatch leaves the sign-in untouched, so the
    // browser it belongs to can still finish it.
    let bound = browser(&headers).filter(|cookie| Some(*cookie) == query.state.as_deref());
    let login = match bound {
        Some(login) => state.db.collection::<Document>("sso_logins").find_one_and_delete(doc! {
            "_id": credential_hash(login), "expiresAt": { "$gt": DateTime::now() },
        }).await?,
        None => None,
    };
    if query.error.is_some() { return Ok(failed(&state, "sso_cancelled")); }
    let (Some(login), Some(code)) = (login, query.code.as_deref()) else { return Ok(failed(&state, "sso_expired")) };
    let (nonce, verifier, back) = (
        login.get_str("nonce").unwrap_or_default(), login.get_str("verifier").unwrap_or_default(),
        login.get_str("return").unwrap_or("/"),
    );

    let identity = async {
        let token = sso.provider.exchange(&sso.config, code, verifier, &redirect_uri(&state)).await?;
        let now = DateTime::now().timestamp_millis() / 1000;
        let verify = |keys: &[_]| verify_id_token(&token, keys, &sso.config.issuer, &sso.config.client_id, nonce, now);
        match verify(&sso.provider.keys(&sso.config, false).await?) {
            Err(TokenError::UnknownKey(_)) => verify(&sso.provider.keys(&sso.config, true).await?),
            other => other,
        }.map_err(|error| format!("ID token rejected: {error}"))
    }.await;
    let identity = match identity {
        Ok(identity) => identity,
        Err(error) => {
            eprintln!("SSO sign-in failed: {error}");
            return Ok(failed(&state, "sso_failed"));
        }
    };
    let (user, workspace) = match sign_in(&state.db, &sso.config.company(), &identity).await {
        Ok(found) => found,
        Err(AccountError::LinkedElsewhere) => return Ok(failed(&state, "sso_account_linked")),
        Err(AccountError::EmailUnverified) => return Ok(failed(&state, "sso_email_unverified")),
        Err(AccountError::Db(error)) => {
            eprintln!("SSO sign-in failed: {}", error.2);
            return Ok(failed(&state, "sso_failed"));
        }
    };
    let exchange = new_secret("zc_").map_err(|_| ApiError::INTERNAL)?;
    state.db.collection::<Document>("sso_codes").insert_one(doc! {
        "_id": credential_hash(&exchange), "userId": user, "workspaceId": workspace, "expiresAt": after(60_000),
        "browser": credential_hash(bound.unwrap_or_default()),
    }).await?;
    let mut landing = Url::parse(&format!("{}/login/sso", state.web_origin)).map_err(|_| ApiError::INTERNAL)?;
    landing.query_pairs_mut().append_pair("code", &exchange).append_pair("return", back);
    Ok(redirect(landing.as_str()))
}

#[derive(Deserialize)]
pub(super) struct ExchangeInput {
    code: String,
}

/// Trades the one-time code from the callback for a normal Zapp session.
pub(super) async fn exchange(State(state): State<AppState>, headers: HeaderMap, Json(input): Json<ExchangeInput>) -> Result<impl IntoResponse, ApiError> {
    enabled(&state)?;
    let browser = browser(&headers).ok_or(INVALID_CODE)?;
    if !input.code.starts_with("zc_") || input.code.len() > 128 { return Err(INVALID_CODE); }
    // From another browser the code is not found, and stays usable by the browser it belongs to.
    let code = state.db.collection::<Document>("sso_codes").find_one_and_delete(doc! {
        "_id": credential_hash(&input.code), "browser": credential_hash(browser), "expiresAt": { "$gt": DateTime::now() },
    }).await?.ok_or(INVALID_CODE)?;
    let user = code.get_str("userId").map_err(|_| INVALID_CODE)?;
    let session = start_session(&state.db, user, code.get_str("workspaceId").ok()).await?;
    Ok(([(header::CACHE_CONTROL, "no-store".to_owned()), (header::SET_COOKIE, browser_cookie(&state, "", 0))], Json(session)))
}
