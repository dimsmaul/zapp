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
    let router = app::router_with(lazy_database().await, None, Some(config("https://sso.test/").into()));
    let credentials = json!({ "email": "a@b.test", "password": "a long enough password" });
    for path in ["/api/v1/auth/login", "/api/v1/auth/register"] {
        let (status, body) = send(&router, post(path, credentials.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(body["code"], "PASSWORD_SIGN_IN_DISABLED", "{path}");
    }
    let (_, body) = send(&router, Request::get("/api/v1/config").body(Body::empty()).unwrap()).await;
    assert_eq!(body["auth"], json!({ "password": false, "sso": { "name": "Keycloak" }, "kratos": null }));
}

#[tokio::test]
async fn config_without_sso_offers_passwords() {
    let router = app::router(lazy_database().await);
    let (_, body) = send(&router, Request::get("/api/v1/config").body(Body::empty()).unwrap()).await;
    assert_eq!(body["auth"], json!({ "password": true, "sso": null, "kratos": null }));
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
    let router = app::router_with(database.clone(), None, Some(config(&issuer).into()));
    // `cookie` is what the browser sends back: the sign-in is bound to the browser that started it.
    let call = |path: String, cookie: Option<String>| {
        let router = router.clone();
        let mut request = Request::get(path);
        if let Some(cookie) = cookie { request = request.header("cookie", cookie); }
        async move { router.oneshot(request.body(Body::empty()).unwrap()).await.unwrap() }
    };
    let exchange = |code: &str, cookie: Option<String>| {
        let mut request = post("/api/v1/auth/sso/exchange", json!({ "code": code }));
        if let Some(cookie) = cookie { request.headers_mut().insert("cookie", cookie.parse().unwrap()); }
        send(&router, request)
    };

    // Start: sends the browser to the provider with PKCE, state and nonce, and remembers where to come back to.
    let start = |back: &str| call(format!("/api/v1/auth/sso/start?return={}", url::form_urlencoded::byte_serialize(back.as_bytes()).collect::<String>()), None);
    let authorize_from = |response: &axum::response::Response, code: &str, nonce_override: Option<&str>| {
        assert_eq!(response.status(), StatusCode::FOUND);
        let set_cookie = response.headers()["set-cookie"].to_str().unwrap().to_owned();
        assert!(set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Lax") && set_cookie.contains("Path=/api/v1/auth/sso"), "{set_cookie}");
        let authorize = location(response);
        let nonce = query(&authorize, "nonce").unwrap();
        codes.0.lock().unwrap().insert(code.into(), (nonce_override.map_or(nonce, str::to_owned), query(&authorize, "code_challenge").unwrap()));
        (query(&authorize, "state").unwrap(), set_cookie.split(';').next().unwrap().to_owned())
    };

    let response = start("/login?ref=extension&state=s1").await;
    let authorize = location(&response);
    assert_eq!(authorize.path(), "/authorize");
    for (key, value) in [("response_type", "code"), ("client_id", "zapp"), ("scope", "openid email profile"), ("code_challenge_method", "S256")] {
        assert_eq!(query(&authorize, key).as_deref(), Some(value), "{key}");
    }
    let (state, cookie) = authorize_from(&response, "c1", None);
    let back = call(format!("/api/v1/auth/sso/callback?code=c1&state={state}"), Some(cookie.clone())).await;
    assert_eq!(back.status(), StatusCode::FOUND);
    let landing = location(&back);
    assert_eq!(landing.path(), "/login/sso");
    assert_eq!(query(&landing, "return").as_deref(), Some("/login?ref=extension&state=s1"));
    let code = query(&landing, "code").unwrap();
    assert!(code.starts_with("zc_"));

    // The code only works in the browser that started the sign-in.
    assert_eq!(exchange(&code, None).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(exchange(&code, Some("zapp_sso=someone-else".into())).await.0, StatusCode::BAD_REQUEST);
    let (status, session) = exchange(&code, Some(cookie.clone())).await;
    assert_eq!(status, StatusCode::OK);
    assert!(session["token"].as_str().unwrap().starts_with("zs_"));
    assert_eq!(session["user"]["email"], "ana@acme.test");
    let company = database.collection::<mongodb::bson::Document>("workspaces").find_one(doc! { "ssoIssuer": &issuer }).await.unwrap().unwrap();
    assert_eq!(session["workspaceId"], company.get_str("_id").unwrap());
    // The code works once.
    assert_eq!(exchange(&code, Some(cookie.clone())).await.0, StatusCode::BAD_REQUEST);

    let error = |response: axum::response::Response| query(&location(&response), "error");
    // A replayed callback finds its state already used.
    assert_eq!(error(call(format!("/api/v1/auth/sso/callback?code=c1&state={state}"), Some(cookie)).await).as_deref(), Some("sso_expired"));
    // Login CSRF: someone else's callback link opened in this browser (no cookie, or this browser's own) is refused,
    // and the sign-in it belongs to still works for the browser that started it.
    let (theirs, their_cookie) = authorize_from(&start("/").await, "c-csrf", None);
    let (_, my_cookie) = authorize_from(&start("/").await, "c-unused", None);
    for cookie in [None, Some(my_cookie)] {
        assert_eq!(error(call(format!("/api/v1/auth/sso/callback?code=c-csrf&state={theirs}"), cookie).await).as_deref(), Some("sso_expired"));
    }
    let back = call(format!("/api/v1/auth/sso/callback?code=c-csrf&state={theirs}"), Some(their_cookie)).await;
    assert_eq!(location(&back).path(), "/login/sso");
    // Cancelled at the provider.
    let (state, cookie) = authorize_from(&start("/").await, "c-cancel", None);
    assert_eq!(error(call(format!("/api/v1/auth/sso/callback?error=access_denied&state={state}"), Some(cookie)).await).as_deref(), Some("sso_cancelled"));
    // A token minted for another sign-in (wrong nonce).
    let (state, cookie) = authorize_from(&start("/").await, "c2", Some("someone-elses-nonce"));
    assert_eq!(error(call(format!("/api/v1/auth/sso/callback?code=c2&state={state}"), Some(cookie)).await).as_deref(), Some("sso_failed"));

    // An open redirect in `return` comes back as `/`.
    let (state, cookie) = authorize_from(&start("//evil.test").await, "c3", None);
    let back = call(format!("/api/v1/auth/sso/callback?code=c3&state={state}"), Some(cookie)).await;
    assert_eq!(query(&location(&back), "return").as_deref(), Some("/"));
    database.drop().await.unwrap();
}

/// A stand-in for Kratos' `/sessions/whoami`: the cookie value picks the answer.
async fn fake_kratos() -> String {
    use axum::{Json, Router, http::{HeaderMap, StatusCode}, routing::get};
    async fn whoami(headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
        let cookie = headers.get("cookie").and_then(|value| value.to_str().ok()).unwrap_or_default();
        let (id, email, verified) = match cookie {
            "ory_kratos_session=ana" => ("kratos-ana", "ana@acme.test", true),
            "ory_kratos_session=unverified" => ("kratos-pw", "pw@acme.test", false),
            "ory_kratos_session=stranger" => ("kratos-new", "new@acme.test", false),
            _ => return Err(StatusCode::UNAUTHORIZED),
        };
        Ok(Json(json!({ "active": true, "identity": {
            "id": id, "traits": { "email": email, "name": "Ana" },
            "verifiable_addresses": [{ "value": email, "verified": verified }],
            "metadata_public": { "roles": ["zapp-admin"] },
        } })))
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, Router::new().route("/sessions/whoami", get(whoami))).await.unwrap() });
    url
}

#[tokio::test]
#[ignore = "requires an isolated MongoDB database in ZAPP_TEST_MONGODB_URI"]
async fn kratos_session_becomes_a_zapp_session() {
    let database = test_database().await;
    database.collection("users").insert_one(doc! { "_id": "pw", "email": "pw@acme.test", "passwordHash": "x" }).await.unwrap();
    let kratos = fake_kratos().await;
    let config = zapp_backend::feature::sso::KratosConfig { public_url: kratos.clone(), workspace: "Zapp".into(), admin_role: "zapp-admin".into() };
    let router = app::router_with(database.clone(), None, Some(config.into()));
    let web = std::env::var("ZAPP_WEB_ORIGIN").unwrap_or_else(|_| "http://localhost:5173".into());
    let exchange = |origin: Option<&str>, cookie: Option<&str>| {
        let mut request = post("/api/v1/auth/kratos/exchange", json!({}));
        if let Some(origin) = origin { request.headers_mut().insert("origin", origin.parse().unwrap()); }
        if let Some(cookie) = cookie { request.headers_mut().insert("cookie", format!("other=1; ory_kratos_session={cookie}").parse().unwrap()); }
        send(&router, request)
    };

    let (_, config) = send(&router, Request::get("/api/v1/config").body(Body::empty()).unwrap()).await;
    assert_eq!(config["auth"]["kratos"]["url"], kratos);
    // The Kratos cookie goes to every subdomain, so only Zapp's own web app may trade it.
    assert_eq!(exchange(None, Some("ana")).await.0, StatusCode::FORBIDDEN);
    assert_eq!(exchange(Some("https://evil.dimsmaul.my.id"), Some("ana")).await.0, StatusCode::FORBIDDEN);
    let (status, body) = exchange(Some(&web), None).await;
    assert_eq!((status, body["code"].clone()), (StatusCode::UNAUTHORIZED, json!("NO_KRATOS_SESSION")));
    assert_eq!(exchange(Some(&web), Some("expired")).await.0, StatusCode::UNAUTHORIZED);

    let (status, session) = exchange(Some(&web), Some("ana")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(session["token"].as_str().unwrap().starts_with("zs_"));
    assert_eq!(session["user"]["email"], "ana@acme.test");
    let company = database.collection::<mongodb::bson::Document>("workspaces").find_one(doc! { "ssoIssuer": &kratos }).await.unwrap().unwrap();
    assert_eq!(session["workspaceId"], company.get_str("_id").unwrap());

    // An address Kratos has not verified never claims an existing account...
    let (status, body) = exchange(Some(&web), Some("unverified")).await;
    assert_eq!((status, body["code"].clone()), (StatusCode::FORBIDDEN, json!("EMAIL_UNVERIFIED")));
    // ...nor joins the company workspace: anyone can register at Kratos.
    let (status, body) = exchange(Some(&web), Some("stranger")).await;
    assert_eq!((status, body["code"].clone()), (StatusCode::FORBIDDEN, json!("EMAIL_UNVERIFIED")));
    assert!(database.collection::<mongodb::bson::Document>("users").find_one(doc! { "email": "new@acme.test" }).await.unwrap().is_none());
    // A second session cookie (set by another subdomain to sign this browser into its account) is refused.
    let (status, body) = exchange(Some(&web), Some("ana; ory_kratos_session=stranger")).await;
    assert_eq!((status, body["code"].clone()), (StatusCode::UNAUTHORIZED, json!("NO_KRATOS_SESSION")));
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
    let router = app::router_with(database.clone(), None, Some(config("https://sso.test/").into()));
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
