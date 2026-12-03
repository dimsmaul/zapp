use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use mongodb::{Client, Database, bson::{DateTime, doc}};
use serde_json::{Value, json};
use tower::ServiceExt;
use zapp_backend::{app, capture::credential_hash, db, feature::sso::SsoConfig};

fn config(issuer: &str) -> SsoConfig {
    SsoConfig {
        issuer: issuer.to_owned(), client_id: "zapp".into(), client_secret: "secret".into(), name: "Keycloak".into(),
        scopes: "openid email profile".into(), workspace: "Acme".into(), admin_role: "zapp-admin".into(),
    }
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn post(path: &str, body: Value) -> Request<Body> {
    Request::post(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap()
}

async fn lazy_database() -> Database {
    // Nothing here reaches the database, so it never needs to connect.
    Client::with_uri_str("mongodb://127.0.0.1:1/?serverSelectionTimeoutMS=100").await.unwrap().database("unused")
}

#[tokio::test]
async fn password_sign_in_is_off_with_sso() {
    let router = app::router_with(lazy_database().await, None, Some(config("https://sso.test/")));
    let credentials = json!({ "email": "a@b.test", "password": "a long enough password" });
    for path in ["/api/v1/auth/login", "/api/v1/auth/register"] {
        let (status, body) = send(&router, post(path, credentials.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(body["code"], "PASSWORD_SIGN_IN_DISABLED", "{path}");
    }
    let (_, body) = send(&router, Request::get("/api/v1/config").body(Body::empty()).unwrap()).await;
    assert_eq!(body["auth"], json!({ "password": false, "sso": { "name": "Keycloak" } }));
}

#[tokio::test]
async fn config_without_sso_offers_passwords() {
    let router = app::router(lazy_database().await);
    let (_, body) = send(&router, Request::get("/api/v1/config").body(Body::empty()).unwrap()).await;
    assert_eq!(body["auth"], json!({ "password": true, "sso": null }));
}

async fn test_database() -> Database {
    let client = Client::with_uri_str(std::env::var("ZAPP_TEST_MONGODB_URI").unwrap()).await.unwrap();
    let database = client.database(&format!("zapp_test_{}", mongodb::bson::oid::ObjectId::new()));
    db::migrate(&database).await.unwrap();
    database
}

#[tokio::test]
#[ignore = "requires an isolated MongoDB database in ZAPP_TEST_MONGODB_URI"]
async fn invitations_are_off_with_sso() {
    let database = test_database().await;
    let later = DateTime::from_millis(DateTime::now().timestamp_millis() + 3_600_000);
    database.collection("workspace_members").insert_one(doc! { "_id": "m1", "workspaceId": "w1", "userId": "owner", "role": "owner" }).await.unwrap();
    database.collection("user_sessions").insert_one(doc! { "_id": credential_hash("owner-token"), "userId": "owner", "activeWorkspaceId": "w1", "expiresAt": later }).await.unwrap();
    let router = app::router_with(database.clone(), None, Some(config("https://sso.test/")));
    let authed = |request: Request<Body>| {
        let (mut parts, body) = request.into_parts();
        parts.headers.insert("authorization", "Bearer owner-token".parse().unwrap());
        Request::from_parts(parts, body)
    };
    let (status, body) = send(&router, authed(post("/api/v1/workspaces/w1/invitations", json!({ "email": "c@d.test" })))).await;
    assert_eq!((status, body["code"].clone()), (StatusCode::FORBIDDEN, json!("INVITES_DISABLED")));
    let token = format!("zi_{}", "a".repeat(43));
    let (status, body) = send(&router, authed(post(&format!("/api/v1/invitations/{token}/accept"), json!({})))).await;
    assert_eq!((status, body["code"].clone()), (StatusCode::FORBIDDEN, json!("INVITES_DISABLED")));
    database.drop().await.unwrap();
}
