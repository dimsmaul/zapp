mod account;
mod config;
mod controller;
mod kratos;
mod provider;
mod token;

use axum::{Router, http::StatusCode, routing::{get, post}};

use crate::adapter::http::{ApiError, AppState};

pub use config::{External, KratosConfig, SsoConfig};

pub(crate) const PASSWORD_SIGN_IN_DISABLED: ApiError = ApiError(
    StatusCode::FORBIDDEN, "PASSWORD_SIGN_IN_DISABLED", "This server signs in through SSO.",
);
pub(crate) const INVITES_DISABLED: ApiError = ApiError(
    StatusCode::FORBIDDEN, "INVITES_DISABLED", "Members join through SSO on this server, not by invitation.",
);

/// The external sign-in the running server uses. Held once, in an `Arc`, so the size gap between variants is fine.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Sso {
    Oidc(Oidc),
    Kratos(Kratos),
}

pub(crate) struct Oidc {
    pub config: SsoConfig,
    pub provider: provider::Provider,
}

pub(crate) struct Kratos {
    pub config: KratosConfig,
    pub http: reqwest::Client,
}

impl Sso {
    pub(crate) fn new(external: External) -> Self {
        match external {
            External::Oidc(config) => Self::Oidc(Oidc { config, provider: provider::Provider::new() }),
            External::Kratos(config) => Self::Kratos(Kratos {
                config,
                http: reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(10))
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .expect("the HTTP client builds with static settings"),
            }),
        }
    }
}

/// Public. Without SSO configured, every route answers 404.
pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/auth/sso/start", get(controller::start))
        .route("/api/v1/auth/sso/callback", get(controller::callback))
        .route("/api/v1/auth/sso/exchange", post(controller::exchange))
        .route("/api/v1/auth/kratos/exchange", post(kratos::exchange))
}
