use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use mongodb::{
    Client,
    bson::{DateTime, doc},
};
use tower::ServiceExt;
use zapp_backend::{app, capture::credential_hash, db};

async fn json(response: axum::response::Response) -> serde_json::Value {
    serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap()).unwrap()
}

#[tokio::test]
#[ignore = "requires an isolated MongoDB database in ZAPP_TEST_MONGODB_URI"]
async fn reproductions_are_only_as_visible_as_their_report() {
    let client = Client::with_uri_str(std::env::var("ZAPP_TEST_MONGODB_URI").unwrap()).await.unwrap();
    let database = client.database(&format!("zapp_test_{}", mongodb::bson::oid::ObjectId::new()));
    db::migrate(&database).await.unwrap();
    let later = DateTime::from_millis(DateTime::now().timestamp_millis() + 3_600_000);
    database.collection("workspace_members").insert_many([
        doc! { "_id": "m-alice", "workspaceId": "w1", "userId": "alice", "role": "member" },
        doc! { "_id": "m-carol", "workspaceId": "w1", "userId": "carol", "role": "member" },
    ]).await.unwrap();
    database.collection("user_sessions").insert_many([
        doc! { "_id": credential_hash("alice-token"), "userId": "alice", "activeWorkspaceId": "w1", "expiresAt": later },
        doc! { "_id": credential_hash("carol-token"), "userId": "carol", "activeWorkspaceId": "w1", "expiresAt": later },
    ]).await.unwrap();
    let report = |id: &str, visibility: &str| doc! {
        "_id": id, "workspaceId": "w1", "draftId": format!("draft-{id}"), "visibility": visibility,
        "reporterId": "carol", "media": {}, "debuggerStatus": "not_uploaded", "createdAt": DateTime::now(),
    };
    database.collection("reports").insert_many([report("r-restricted", "restricted"), report("r-private", "private")]).await.unwrap();
    let reproduction = |id: &str, report: &str| doc! {
        "_id": id, "workspaceId": "w1", "name": id, "reportId": report, "createdBy": "carol", "createdAt": DateTime::now(),
        "stepsJson": r#"[{"method":"GET"}]"#, "stepCount": 1, "headersJson": r#"[{"name":"Authorization","value":"secret"}]"#,
    };
    database.collection("reproductions").insert_many([
        reproduction("rp-restricted", "r-restricted"), reproduction("rp-private", "r-private"),
    ]).await.unwrap();
    // Saved before step counts were stored: the migration fills it in.
    database.collection("reproductions").insert_one(doc! {
        "_id": "rp-old", "workspaceId": "w1", "name": "old", "reportId": "r-private", "createdBy": "carol",
        "createdAt": DateTime::now(), "stepsJson": r#"[{},{},{}]"#, "headersJson": "[]",
    }).await.unwrap();
    db::migrate(&database).await.unwrap();

    let router = app::router(database.clone());
    let get = |path: &str, token: &str| Request::get(path).header("authorization", format!("Bearer {token}")).body(Body::empty()).unwrap();
    let ids = |body: serde_json::Value| {
        let mut ids: Vec<String> = body["items"].as_array().unwrap().iter().map(|item| item["id"].as_str().unwrap().to_owned()).collect();
        ids.sort();
        ids
    };

    let alice = json(router.clone().oneshot(get("/api/v1/reproductions", "alice-token")).await.unwrap()).await;
    assert_eq!(ids(alice.clone()), ["rp-old", "rp-private"]);
    assert!(alice["items"].as_array().unwrap().iter().all(|item| item.get("headers").is_none()));
    let old = alice["items"].as_array().unwrap().iter().find(|item| item["id"] == "rp-old").unwrap();
    assert_eq!(old["stepCount"], 3);
    assert_eq!(router.clone().oneshot(get("/api/v1/reproductions/rp-restricted", "alice-token")).await.unwrap().status(), StatusCode::NOT_FOUND);

    let carol = json(router.clone().oneshot(get("/api/v1/reproductions", "carol-token")).await.unwrap()).await;
    assert_eq!(ids(carol), ["rp-old", "rp-private", "rp-restricted"]);
    let detail = router.clone().oneshot(get("/api/v1/reproductions/rp-restricted", "carol-token")).await.unwrap();
    assert_eq!(detail.status(), StatusCode::OK);
    assert_eq!(json(detail).await["headers"][0]["value"], "secret");

    let page = json(router.clone().oneshot(get("/api/v1/reproductions?limit=1", "carol-token")).await.unwrap()).await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert!(page["nextCursor"].is_string());
    database.drop().await.unwrap();
}
