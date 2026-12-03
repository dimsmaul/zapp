mod account;
mod config;
mod controller;
mod provider;
mod token;

use axum::{Router, http::StatusCode, routing::{get, post}};

use crate::adapter::http::{ApiError, AppState};

pub use config::SsoConfig;

pub(crate) const PASSWORD_SIGN_IN_DISABLED: ApiError = ApiError(
    StatusCode::FORBIDDEN, "PASSWORD_SIGN_IN_DISABLED", "This server signs in through SSO.",
);
pub(crate) const INVITES_DISABLED: ApiError = ApiError(
    StatusCode::FORBIDDEN, "INVITES_DISABLED", "Members join through SSO on this server, not by invitation.",
);

/// SSO as the running server holds it.
pub(crate) struct Sso {
    pub config: SsoConfig,
    pub provider: provider::Provider,
}

impl Sso {
    pub(crate) fn new(config: SsoConfig) -> Self {
        Self { config, provider: provider::Provider::new() }
    }
}

/// Public. Without SSO configured, every route answers 404.
pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/auth/sso/start", get(controller::start))
        .route("/api/v1/auth/sso/callback", get(controller::callback))
        .route("/api/v1/auth/sso/exchange", post(controller::exchange))
}
