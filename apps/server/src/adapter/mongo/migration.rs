use mongodb::{
    Database, IndexModel,
    bson::{DateTime, Document, doc},
    error::{ErrorKind, Result},
    options::IndexOptions,
};
use futures_util::TryStreamExt;
use std::time::Duration;

pub const SCHEMA_VERSION: &str = "007_sso";

pub(crate) async fn is_ready(db: &Database) -> Result<bool> {
    Ok(db
        .collection::<Document>("schema_migrations")
        .find_one(doc! { "_id": SCHEMA_VERSION })
        .await?
        .is_some())
}

pub async fn migrate(db: &Database) -> Result<()> {
    for (name, fields) in [
        ("schema_migrations", &[][..]),
        ("users", &[("email", "string")][..]),
        (
            "user_sessions",
            &[("userId", "string"), ("expiresAt", "date")][..],
        ),
        ("workspaces", &[("name", "string")][..]),
        (
            "workspace_members",
            &[
                ("workspaceId", "string"),
                ("userId", "string"),
                ("role", "string"),
            ][..],
        ),
        (
            "capture_keys",
            &[
                ("workspaceId", "string"),
                ("keyHash", "string"),
                ("allowedOrigins", "array"),
            ][..],
        ),
        (
            "capture_tokens",
            &[
                ("workspaceId", "string"),
                ("keyId", "string"),
                ("origin", "string"),
                ("expiresAt", "date"),
            ][..],
        ),
        (
            "capture_drafts",
            &[
                ("workspaceId", "string"),
                ("status", "string"),
                ("artifacts", "object"),
                ("expiresAt", "date"),
            ][..],
        ),
        (
            "reports",
            &[
                ("workspaceId", "string"),
                ("draftId", "string"),
                ("visibility", "string"),
                ("media", "object"),
                ("debuggerStatus", "string"),
                ("createdAt", "date"),
            ][..],
        ),
        (
            "share_links",
            &[("reportId", "string"), ("tokenHash", "string")][..],
        ),
        (
            "ingestion_jobs",
            &[
                ("reportId", "string"),
                ("kind", "string"),
                ("status", "string"),
                ("attempts", "int"),
                ("nextAttemptAt", "date"),
            ][..],
        ),
        (
            "report_events",
            &[
                ("reportId", "string"),
                ("offsetMs", "int"),
                ("category", "string"),
                ("kind", "string"),
                ("schemaVersion", "int"),
                ("data", "object"),
            ][..],
        ),
    ] {
        create_collection(db, name, fields).await?;
    }

    for (collection, indexes) in [
        (
            "users",
            vec![index("unique_email", doc! {"email": 1}, true)],
        ),
        ("user_sessions", vec![expiration_index()]),
        (
            "workspace_members",
            vec![
                index("unique_member", doc! {"workspaceId": 1, "userId": 1}, true),
                index("user_workspaces", doc! {"userId": 1}, false),
            ],
        ),
        (
            "capture_keys",
            vec![
                index("unique_capture_key", doc! {"keyHash": 1}, true),
                index("workspace_keys", doc! {"workspaceId": 1}, false),
            ],
        ),
        ("capture_tokens", vec![expiration_index()]),
        (
            "capture_drafts",
            vec![index(
                "draft_cleanup",
                doc! {"status": 1, "expiresAt": 1},
                false,
            )],
        ),
        (
            "reports",
            vec![
                index("unique_draft", doc! {"draftId": 1}, true),
                index(
                    "workspace_reports",
                    doc! {"workspaceId": 1, "createdAt": -1, "_id": -1},
                    false,
                ),
            ],
        ),
        (
            "share_links",
            vec![
                index("unique_share_token", doc! {"tokenHash": 1}, true),
                index("report_links", doc! {"reportId": 1}, false),
            ],
        ),
        (
            "ingestion_jobs",
            vec![
                index("unique_report_job", doc! {"reportId": 1, "kind": 1}, true),
                index("due_jobs", doc! {"status": 1, "nextAttemptAt": 1}, false),
                index("expired_leases", doc! {"status": 1, "leaseUntil": 1}, false),
            ],
        ),
        (
            "report_events",
            vec![
                index(
                    "report_timeline",
                    doc! {"reportId": 1, "offsetMs": 1, "_id": 1},
                    false,
                ),
                index(
                    "report_category_timeline",
                    doc! {"reportId": 1, "category": 1, "offsetMs": 1, "_id": 1},
                    false,
                ),
            ],
        ),
    ] {
        db.collection::<Document>(collection)
            .create_indexes(indexes)
            .await?;
    }

    record_migration(db, "001_capture").await?;
    for (name, fields) in [
        ("workspace_invitations", &[("workspaceId", "string"), ("email", "string"), ("expiresAt", "date")][..]),
        ("auth_attempts", &[("count", "int"), ("expiresAt", "date")][..]),
        ("artifact_cleanup", &[("objectKey", "string"), ("attempts", "int"), ("nextAttemptAt", "date")][..]),
        ("report_event_details", &[("reportId", "string"), ("detail", "object")][..]),
    ] {
        create_collection(db, name, fields).await?;
    }
    for name in ["workspace_invitations", "auth_attempts"] {
        db.collection::<Document>(name).create_index(expiration_index()).await?;
    }
    db.collection::<Document>("artifact_cleanup")
        .create_index(index("due_cleanup", doc! { "nextAttemptAt": 1 }, false))
        .await?;
    db.collection::<Document>("report_event_details")
        .create_index(index("event_details_report", doc! { "reportId": 1 }, false))
        .await?;
    record_migration(db, "002_mvp_endpoints").await?;

    create_collection(db, "report_comments", &[
        ("reportId", "string"), ("authorId", "string"), ("body", "string"), ("createdAt", "date"),
    ]).await?;
    db.collection::<Document>("report_comments")
        .create_index(index("report_comments_timeline", doc! { "reportId": 1, "createdAt": 1, "_id": 1 }, false))
        .await?;
    record_migration(db, "003_comments").await?;

    create_collection(db, "folders", &[("workspaceId", "string"), ("name", "string"), ("createdAt", "date")]).await?;
    db.collection::<Document>("folders")
        .create_index(index("folders_by_workspace", doc! { "workspaceId": 1, "name": 1 }, false))
        .await?;
    create_collection(db, "recording_links", &[("workspaceId", "string"), ("token", "string"), ("createdAt", "date")]).await?;
    db.collection::<Document>("recording_links")
        .create_index(index("recording_links_token", doc! { "token": 1 }, true))
        .await?;
    record_migration(db, "004_folders").await?;

    create_collection(db, "reproductions", &[("workspaceId", "string"), ("name", "string"), ("reportId", "string"), ("createdAt", "date")]).await?;
    db.collection::<Document>("reproductions")
        .create_index(index("reproductions_by_workspace", doc! { "workspaceId": 1, "createdAt": -1 }, false))
        .await?;
    record_migration(db, "005_reproductions").await?;

    // The worker's abandoned-draft sweep uses the existing draft_cleanup index on {status, expiresAt}.
    backfill_step_counts(db).await?;
    // Personal access tokens were created implicitly by the first insert; give them a validator and an index.
    create_collection(db, "api_tokens", &[("userId", "string")]).await?;
    db.collection::<Document>("api_tokens")
        .create_index(index("tokens_by_user", doc! { "userId": 1, "createdAt": -1 }, false)).await?;
    // Lookups that scanned their collection: a report's reproductions (also inside the report-delete transaction),
    // the sessions that had a workspace selected (leaving or deleting a workspace clears it; the prefix serves the
    // delete, both fields the leave), and a folder's reports.
    db.collection::<Document>("reproductions")
        .create_index(index("reproductions_by_report", doc! { "reportId": 1 }, false)).await?;
    db.collection::<Document>("user_sessions")
        .create_index(index("sessions_by_workspace", doc! { "activeWorkspaceId": 1, "userId": 1 }, false)).await?;
    db.collection::<Document>("reports")
        .create_index(index("reports_by_folder", doc! { "workspaceId": 1, "folderId": 1 }, false)).await?;
    record_migration(db, "006_review_fixes").await?;

    // SSO: one account per provider identity, one company workspace per provider, and the short-lived sign-in
    // state (10 minutes) and exchange codes (60 seconds), which expire on their own.
    let only_with = |field: &str| doc! { field: { "$exists": true } };
    db.collection::<Document>("users").create_index(IndexModel::builder()
        .keys(doc! { "sso.issuer": 1, "sso.subject": 1 })
        .options(IndexOptions::builder().name("users_by_sso".to_owned()).unique(true).partial_filter_expression(only_with("sso")).build())
        .build()).await?;
    db.collection::<Document>("workspaces").create_index(IndexModel::builder()
        .keys(doc! { "ssoIssuer": 1 })
        .options(IndexOptions::builder().name("workspace_by_sso".to_owned()).unique(true).partial_filter_expression(only_with("ssoIssuer")).build())
        .build()).await?;
    for name in ["sso_logins", "sso_codes"] {
        create_collection(db, name, &[("expiresAt", "date")]).await?;
        db.collection::<Document>(name).create_index(expiration_index()).await?;
    }
    record_migration(db, SCHEMA_VERSION).await
}

/// The reproduction list no longer loads each reproduction's steps, so it reads a stored count. Adds it to
/// reproductions saved before the count existed.
async fn backfill_step_counts(db: &Database) -> Result<()> {
    let reproductions = db.collection::<Document>("reproductions");
    let mut missing = reproductions.find(doc! { "stepCount": { "$exists": false } })
        .projection(doc! { "stepsJson": 1 }).await?;
    while let Some(reproduction) = missing.try_next().await? {
        let steps = reproduction.get_str("stepsJson").ok()
            .and_then(|text| serde_json::from_str::<Vec<serde_json::Value>>(text).ok())
            .map_or(0, |steps| steps.len() as i32);
        reproductions.update_one(doc! { "_id": reproduction.get("_id") }, doc! { "$set": { "stepCount": steps } }).await?;
    }
    Ok(())
}

async fn record_migration(db: &Database, version: &str) -> Result<()> {
    db.collection::<Document>("schema_migrations")
        .update_one(
            doc! { "_id": version },
            doc! { "$setOnInsert": { "appliedAt": DateTime::now() } },
        )
        .upsert(true)
        .await?;
    Ok(())
}

async fn create_collection(db: &Database, name: &str, fields: &[(&str, &str)]) -> Result<()> {
    let mut required = vec!["_id"];
    let mut properties = doc! { "_id": { "bsonType": "string" } };
    for &(field, field_type) in fields {
        required.push(field);
        properties.insert(field, doc! { "bsonType": field_type });
    }
    if name == "reports" {
        properties.insert("visibility", doc! { "enum": ["private", "public", "restricted"] });
        properties.insert(
            "debuggerStatus",
            doc! { "enum": ["not_uploaded", "pending", "processing", "ready", "failed"] },
        );
    }
    let validator = doc! { "$jsonSchema": {
        "bsonType": "object", "required": required, "properties": properties
    }};
    match db
        .create_collection(name)
        .validator(validator.clone())
        .await
    {
        Ok(()) => Ok(()),
        Err(error) if matches!(error.kind.as_ref(), ErrorKind::Command(e) if e.code == 48) => {
            db.run_command(doc! { "collMod": name, "validator": validator })
                .await?;
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn index(name: &str, keys: Document, unique: bool) -> IndexModel {
    IndexModel::builder()
        .keys(keys)
        .options(
            IndexOptions::builder()
                .name(name.to_owned())
                .unique(unique)
                .build(),
        )
        .build()
}

fn expiration_index() -> IndexModel {
    IndexModel::builder()
        .keys(doc! { "expiresAt": 1 })
        .options(
            IndexOptions::builder()
                .name("expire_documents".to_owned())
                .expire_after(Duration::ZERO)
                .build(),
        )
        .build()
}
