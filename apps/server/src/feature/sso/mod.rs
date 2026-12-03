mod account;
mod config;
mod token;

use axum::http::StatusCode;

use crate::adapter::http::ApiError;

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
}
