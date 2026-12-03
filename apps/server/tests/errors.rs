use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use tower::ServiceExt;
use zapp_backend::app;

// Rejected by the JSON extractor before any handler runs, so no database is needed (the client connects lazily).
#[tokio::test]
async fn extractor_rejections_use_the_error_envelope() {
    let client = mongodb::Client::with_uri_str("mongodb://127.0.0.1:1/?serverSelectionTimeoutMS=100").await.unwrap();
    let router = app::router(client.database("unused"));
    let response = router.oneshot(
        Request::post("/api/v1/auth/login").header("content-type", "application/json").body(Body::from("{not json")).unwrap(),
    ).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response.headers()["content-type"], "application/json");
    let body: serde_json::Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(body["code"], "BAD_REQUEST");
    assert!(body["message"].as_str().unwrap().len() > 0);
}
