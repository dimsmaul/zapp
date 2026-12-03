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

/// A stand-in OIDC provider: discovery, JWKS, and a token endpoint that signs an ID token with the test key.
/// The test tells it, per authorization code, which nonce to put in the token and which PKCE challenge to expect.
mod provider {
    use std::{collections::HashMap, sync::{Arc, Mutex}};

    use axum::{Form, Json, Router, extract::State, http::{HeaderMap, StatusCode}, routing::{get, post}};
    use base64::{Engine, engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}};
    use ring::{rand::SystemRandom, signature::{RSA_PKCS1_SHA256, RsaKeyPair}};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};

    const KEY: &[u8] = include_bytes!("fixtures/oidc-test-key.pk8");

    #[derive(Clone, Default)]
    pub struct Codes(pub Arc<Mutex<HashMap<String, (String, String)>>>);

    pub async fn start(redirect_uri: String) -> (String, Codes) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        // Rauthy's issuer ends with a slash; so does this one.
        let issuer = format!("http://{}/", listener.local_addr().unwrap());
        let codes = Codes::default();
        let state = (issuer.clone(), redirect_uri, codes.clone());
        let app = Router::new()
            .route("/.well-known/openid-configuration", get(|State((issuer, _, _)): State<(String, String, Codes)>| async move {
                Json(json!({
                    "issuer": issuer, "authorization_endpoint": format!("{issuer}authorize"),
                    "token_endpoint": format!("{issuer}token"), "jwks_uri": format!("{issuer}jwks"),
                }))
            }))
            .route("/jwks", get(|| async {
                let pair = RsaKeyPair::from_pkcs8(KEY).unwrap();
                let public = ring::rsa::PublicKeyComponents::<Vec<u8>>::from(pair.public());
                Json(json!({ "keys": [
                    { "kty": "EC", "kid": "ec", "crv": "P-256", "x": "AA", "y": "AA" },
                    { "kty": "RSA", "kid": "k1", "n": URL_SAFE_NO_PAD.encode(public.n), "e": URL_SAFE_NO_PAD.encode(public.e) },
                ] }))
            }))
            .route("/token", post(token))
            .with_state(state);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (issuer, codes)
    }

    async fn token(
        State((issuer, redirect_uri, codes)): State<(String, String, Codes)>,
        headers: HeaderMap,
        Form(form): Form<HashMap<String, String>>,
    ) -> Result<Json<Value>, StatusCode> {
        let basic = format!("Basic {}", STANDARD.encode("zapp:secret"));
        if headers.get("authorization").and_then(|value| value.to_str().ok()) != Some(basic.as_str())
            || form.get("grant_type").map(String::as_str) != Some("authorization_code")
            || form.get("redirect_uri") != Some(&redirect_uri) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let (nonce, challenge) = codes.0.lock().unwrap().remove(form.get("code").ok_or(StatusCode::BAD_REQUEST)?).ok_or(StatusCode::BAD_REQUEST)?;
        let verifier = form.get("code_verifier").ok_or(StatusCode::BAD_REQUEST)?;
        if URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) != challenge { return Err(StatusCode::BAD_REQUEST); }
        let claims = json!({
            "iss": issuer, "aud": "zapp", "sub": "sub-1", "exp": chrono_now() + 300, "nonce": nonce,
            "email": "ana@acme.test", "email_verified": true, "name": "Ana", "roles": ["zapp-admin"],
        });
        let pair = RsaKeyPair::from_pkcs8(KEY).unwrap();
        let input = format!("{}.{}", URL_SAFE_NO_PAD.encode(json!({ "alg": "RS256", "kid": "k1" }).to_string()), URL_SAFE_NO_PAD.encode(claims.to_string()));
        let mut signature = vec![0; pair.public().modulus_len()];
        pair.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), input.as_bytes(), &mut signature).unwrap();
        Ok(Json(json!({ "access_token": "opaque", "token_type": "Bearer", "id_token": format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature)) })))
    }

    fn chrono_now() -> i64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
    }
}

fn location(response: &axum::response::Response) -> url::Url {
    let location = response.headers()["location"].to_str().unwrap();
    url::Url::parse(location).unwrap_or_else(|_| url::Url::parse("http://web.test").unwrap().join(location).unwrap())
}

fn query(url: &url::Url, key: &str) -> Option<String> {
    url.query_pairs().find(|(name, _)| name == key).map(|(_, value)| value.into_owned())
}

#[tokio::test]
#[ignore = "requires an isolated MongoDB database in ZAPP_TEST_MONGODB_URI"]
async fn sso_round_trip() {
    let database = test_database().await;
    let web_origin = std::env::var("ZAPP_WEB_ORIGIN").unwrap_or_else(|_| "http://localhost:5173".into());
    let (issuer, codes) = provider::start(format!("{}/api/v1/auth/sso/callback", web_origin.trim_end_matches('/'))).await;
    let router = app::router_with(database.clone(), None, Some(config(&issuer)));
    let get = |path: String| Request::get(path).body(Body::empty()).unwrap();
    let call = |path: String| { let router = router.clone(); async move { router.oneshot(get(path)).await.unwrap() } };

    // Start: sends the browser to the provider with PKCE, state and nonce, and remembers where to come back to.
    let start = |back: &str| call(format!("/api/v1/auth/sso/start?return={}", url::form_urlencoded::byte_serialize(back.as_bytes()).collect::<String>()));
    let begin = |code: &'static str, nonce_override: Option<&'static str>| {
        let codes = codes.clone();
        let start = start("/login?ref=extension&state=s1");
        async move {
            let response = start.await;
            assert_eq!(response.status(), StatusCode::FOUND);
            let authorize = location(&response);
            assert_eq!(authorize.path(), "/authorize");
            for (key, value) in [("response_type", "code"), ("client_id", "zapp"), ("scope", "openid email profile"), ("code_challenge_method", "S256")] {
                assert_eq!(query(&authorize, key).as_deref(), Some(value), "{key}");
            }
            let nonce = query(&authorize, "nonce").unwrap();
            codes.0.lock().unwrap().insert(code.into(), (nonce_override.map_or(nonce, str::to_owned), query(&authorize, "code_challenge").unwrap()));
            query(&authorize, "state").unwrap()
        }
    };

    let state = begin("c1", None).await;
    let back = call(format!("/api/v1/auth/sso/callback?code=c1&state={state}")).await;
    assert_eq!(back.status(), StatusCode::FOUND);
    let landing = location(&back);
    assert_eq!(landing.path(), "/login/sso");
    assert_eq!(query(&landing, "return").as_deref(), Some("/login?ref=extension&state=s1"));
    let code = query(&landing, "code").unwrap();
    assert!(code.starts_with("zc_"));

    let (status, session) = send(&router, post("/api/v1/auth/sso/exchange", json!({ "code": code }))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(session["token"].as_str().unwrap().starts_with("zs_"));
    assert_eq!(session["user"]["email"], "ana@acme.test");
    let company = database.collection::<mongodb::bson::Document>("workspaces").find_one(doc! { "ssoIssuer": &issuer }).await.unwrap().unwrap();
    assert_eq!(session["workspaceId"], company.get_str("_id").unwrap());
    // The code works once.
    let (status, _) = send(&router, post("/api/v1/auth/sso/exchange", json!({ "code": code }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let error = |response: axum::response::Response| query(&location(&response), "error");
    // A replayed callback finds its state already used.
    assert_eq!(error(call(format!("/api/v1/auth/sso/callback?code=c1&state={state}")).await).as_deref(), Some("sso_expired"));
    // Cancelled at the provider.
    let state = begin("c-cancel", None).await;
    assert_eq!(error(call(format!("/api/v1/auth/sso/callback?error=access_denied&state={state}")).await).as_deref(), Some("sso_cancelled"));
    // A token minted for another sign-in (wrong nonce).
    let state = begin("c2", Some("someone-elses-nonce")).await;
    assert_eq!(error(call(format!("/api/v1/auth/sso/callback?code=c2&state={state}")).await).as_deref(), Some("sso_failed"));

    // An open redirect in `return` comes back as `/`.
    let response = start("//evil.test").await;
    let authorize = location(&response);
    codes.0.lock().unwrap().insert("c3".into(), (query(&authorize, "nonce").unwrap(), query(&authorize, "code_challenge").unwrap()));
    let back = call(format!("/api/v1/auth/sso/callback?code=c3&state={}", query(&authorize, "state").unwrap())).await;
    assert_eq!(query(&location(&back), "return").as_deref(), Some("/"));
    database.drop().await.unwrap();
}

#[tokio::test]
async fn sso_routes_are_absent_without_sso() {
    let router = app::router(lazy_database().await);
    let response = router.oneshot(Request::get("/api/v1/auth/sso/start").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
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
