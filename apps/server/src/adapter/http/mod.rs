mod error;

use axum::{
    Router,
    extract::State,
    http::{Method, StatusCode, header},
    routing::get,
};
use mongodb::Database;
use std::{io, net::SocketAddr};
use tokio::net::TcpListener;
use tower_http::cors::{AllowOrigin, CorsLayer};

pub(crate) use error::ApiError;

use crate::{
    adapter::{mongo, s3::Storage},
    feature::{auth, capture, comments, debugger, folders, mcp, recording_links, reports, reproductions, sso::{self, External}, tokens, workspaces},
};

#[derive(Clone)]
pub(crate) struct AppState {
    pub db: Database,
    pub storage: Option<Storage>,
    pub web_origin: String,
    /// Set when the server signs in through an OIDC provider instead of passwords.
    pub sso: Option<std::sync::Arc<sso::Sso>>,
}

pub fn router(db: Database) -> Router {
    router_with_storage(db, None)
}

pub fn router_with_storage(db: Database, storage: Option<Storage>) -> Router {
    router_with(db, storage, None)
}

pub async fn serve(addr: SocketAddr, db: Database, storage: Option<Storage>, sso: Option<External>) -> io::Result<()> {
    let listener = TcpListener::bind(addr).await?;
    println!(
        "Zapp backend {} listening on http://{}",
        std::env::var("ZAPP_VERSION").unwrap_or_else(|_| "dev".into()),
        listener.local_addr()?
    );
    // On SIGTERM (a redeploy) stop accepting connections and let requests in flight, uploads included, finish.
    axum::serve(listener, router_with(db, storage, sso)).with_graceful_shutdown(shutdown_signal()).await
}

/// Resolves on Ctrl-C or SIGTERM, which is what Docker sends on stop.
pub async fn shutdown_signal() {
    let interrupt = async { let _ = tokio::signal::ctrl_c().await; };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => { signal.recv().await; }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { () = interrupt => {}, () = terminate => {} }
}

pub fn router_with(db: Database, storage: Option<Storage>, sso: Option<External>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "OK" }))
        .route("/readyz", get(ready))
        .merge(capture::router())
        .merge(mcp::router())
        .merge(
            auth::router()
                .merge(sso::router())
                .merge(workspaces::router())
                .merge(capture::member_router())
                .merge(reports::router())
                .merge(tokens::router())
                .merge(comments::router())
                .merge(folders::router())
                .merge(reproductions::router())
                .merge(recording_links::router())
                .merge(debugger::router())
                .layer(
                    CorsLayer::new()
                        .allow_origin(AllowOrigin::mirror_request())
                        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::PATCH, Method::DELETE])
                        .allow_headers([
                            header::AUTHORIZATION,
                            header::CONTENT_TYPE,
                            header::HeaderName::from_static("x-zapp-share-token"),
                            header::HeaderName::from_static("idempotency-key"),
                        ]),
                ),
        )
        .with_state(AppState {
            db,
            storage,
            web_origin: std::env::var("ZAPP_WEB_ORIGIN")
                .unwrap_or_else(|_| "http://localhost:5173".to_owned())
                .trim_end_matches('/')
                .to_owned(),
            sso: sso.map(|external| std::sync::Arc::new(sso::Sso::new(external))),
        })
        .layer(axum::middleware::map_response(envelope_rejections))
}

/// Axum's own extractor rejections (malformed JSON, a wrong content type, a bad path) are plain text. Give them
/// the {code, message} envelope every other error uses, so clients can read one shape.
async fn envelope_rejections(response: axum::response::Response) -> axum::response::Response {
    use axum::response::IntoResponse;
    let plain = response.headers().get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/plain"));
    let status = response.status();
    if !plain || !status.is_client_error() {
        return response;
    }
    let message = axum::body::to_bytes(response.into_body(), 4096).await
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    (status, axum::Json(serde_json::json!({ "code": "BAD_REQUEST", "message": message }))).into_response()
}

async fn ready(State(state): State<AppState>) -> StatusCode {
    match mongo::is_ready(&state.db).await {
        Ok(true) => StatusCode::OK,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}
