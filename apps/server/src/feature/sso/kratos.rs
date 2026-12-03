use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
};
use serde_json::Value;

use super::{Sso, account::{AccountError, sign_in}, token::Identity};
use crate::{adapter::http::{ApiError, AppState}, feature::auth::start_session};

const NO_KRATOS_SESSION: ApiError = ApiError(StatusCode::UNAUTHORIZED, "NO_KRATOS_SESSION", "Sign in first.");
const WRONG_ORIGIN: ApiError = ApiError(StatusCode::FORBIDDEN, "FORBIDDEN", "Sign in from the Zapp web app.");
const ACCOUNT_LINKED: ApiError = ApiError(
    StatusCode::FORBIDDEN, "ACCOUNT_LINKED", "This email is already linked to another sign-in. Ask your Zapp admin.",
);
const EMAIL_UNVERIFIED: ApiError = ApiError(StatusCode::FORBIDDEN, "EMAIL_UNVERIFIED", "Verify your email address first, then sign in again.");
const UNAVAILABLE: ApiError = ApiError(StatusCode::BAD_GATEWAY, "SIGN_IN_UNAVAILABLE", "Sign-in is unavailable. Try again in a moment.");

/// Who a Kratos `/sessions/whoami` answer says is signed in. `None` for an inactive session or one without an email.
/// The email counts as verified only when Kratos lists that exact address as verified; roles come from
/// `metadata_public.roles`, which only Kratos admins can write.
pub(crate) fn kratos_identity(whoami: &Value) -> Option<Identity> {
    if whoami.get("active").and_then(Value::as_bool) != Some(true) { return None; }
    let identity = whoami.get("identity")?;
    let text = |pointer: &str| identity.pointer(pointer).and_then(Value::as_str).filter(|value| !value.is_empty());
    let email = text("/traits/email")?;
    let verified = identity.get("verifiable_addresses").and_then(Value::as_array).into_iter().flatten().any(|address| {
        address.get("value").and_then(Value::as_str).is_some_and(|value| value.eq_ignore_ascii_case(email))
            && address.get("verified").and_then(Value::as_bool) == Some(true)
    });
    Some(Identity {
        subject: text("/id")?.to_owned(),
        email: email.to_owned(),
        email_verified: Some(verified),
        name: text("/traits/name").map(str::to_owned),
        roles: identity.pointer("/metadata_public/roles").and_then(Value::as_array).into_iter().flatten()
            .filter_map(|role| role.as_str().map(str::to_owned)).collect(),
    })
}

/// Trades the browser's Kratos session (its `ory_kratos_session` cookie) for a Zapp session. Only Zapp's own web
/// app may call it: the cookie is shared by every subdomain, so a page on another one must not trade it.
pub(super) async fn exchange(State(state): State<AppState>, headers: HeaderMap) -> Result<impl IntoResponse, ApiError> {
    let Some(Sso::Kratos(kratos)) = state.sso.as_deref() else { return Err(ApiError::NOT_FOUND) };
    if headers.get(header::ORIGIN).and_then(|value| value.to_str().ok()) != Some(state.web_origin.as_str()) {
        return Err(WRONG_ORIGIN);
    }
    // Exactly one session cookie. A second one is what another subdomain sets to sign this browser into its own
    // account (it would be sent first, for a longer path), so two are refused rather than guessed between.
    let cookies: Vec<&str> = headers.get_all(header::COOKIE).iter().filter_map(|value| value.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .filter_map(|cookie| cookie.trim().strip_prefix("ory_kratos_session="))
        .collect();
    let [cookie] = cookies[..] else { return Err(NO_KRATOS_SESSION) };
    if cookie.is_empty() || cookie.len() > 4096 { return Err(NO_KRATOS_SESSION); }
    let response = kratos.http.get(format!("{}/sessions/whoami", kratos.config.public_url))
        .header(header::COOKIE, format!("ory_kratos_session={cookie}"))
        .header(header::ACCEPT, "application/json")
        .send().await.map_err(|error| { eprintln!("Kratos whoami failed: {error}"); UNAVAILABLE })?;
    match response.status() {
        status if status.is_success() => {}
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(NO_KRATOS_SESSION),
        status => { eprintln!("Kratos whoami answered {status}"); return Err(UNAVAILABLE) }
    }
    let whoami: Value = response.json().await.map_err(|_| UNAVAILABLE)?;
    let identity = kratos_identity(&whoami).ok_or(NO_KRATOS_SESSION)?;
    // Anyone can register at Kratos, and signing in here makes them a member of the company workspace. Only an
    // address they have proven they own gets in.
    if identity.email_verified != Some(true) { return Err(EMAIL_UNVERIFIED); }
    let (user, workspace) = match sign_in(&state.db, &kratos.config.company(), &identity).await {
        Ok(found) => found,
        Err(AccountError::LinkedElsewhere) => return Err(ACCOUNT_LINKED),
        Err(AccountError::EmailUnverified) => return Err(EMAIL_UNVERIFIED),
        Err(AccountError::Db(error)) => return Err(error),
    };
    let session = start_session(&state.db, &user, Some(&workspace)).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(session)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::kratos_identity;

    fn whoami(verified: bool) -> serde_json::Value {
        json!({
            "id": "session-1", "active": true,
            "identity": {
                "id": "4c9f2b1e-identity",
                "traits": { "email": "Ana@Acme.test", "name": "Ana" },
                "verifiable_addresses": [{ "value": "ana@acme.test", "via": "email", "verified": verified }],
                "metadata_public": { "roles": ["zapp-admin"] },
            },
        })
    }

    #[test]
    fn reads_the_signed_in_identity() {
        let identity = kratos_identity(&whoami(true)).unwrap();
        assert_eq!(identity.subject, "4c9f2b1e-identity");
        assert_eq!(identity.email, "Ana@Acme.test");
        assert_eq!(identity.email_verified, Some(true));
        assert_eq!(identity.name.as_deref(), Some("Ana"));
        assert_eq!(identity.roles, ["zapp-admin"]);
        assert_eq!(kratos_identity(&whoami(false)).unwrap().email_verified, Some(false));
    }

    #[test]
    fn an_address_kratos_does_not_list_counts_as_unverified() {
        let mut session = whoami(true);
        session["identity"]["verifiable_addresses"] = json!([{ "value": "someone-else@acme.test", "verified": true }]);
        assert_eq!(kratos_identity(&session).unwrap().email_verified, Some(false));
        session["identity"]["metadata_public"] = json!(null);
        assert!(kratos_identity(&session).unwrap().roles.is_empty());
    }

    #[test]
    fn an_inactive_or_incomplete_session_is_no_one() {
        let mut inactive = whoami(true);
        inactive["active"] = json!(false);
        assert!(kratos_identity(&inactive).is_none());
        let mut nameless = whoami(true);
        nameless["identity"]["traits"] = json!({});
        assert!(kratos_identity(&nameless).is_none());
    }
}
