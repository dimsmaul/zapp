use mongodb::{Database, bson::{DateTime, Document, doc, oid::ObjectId}, options::ReturnDocument};

use super::{config::Company, token::Identity};
use crate::{adapter::{http::ApiError, mongo::duplicate_key}, feature::auth::normalize_email};

#[derive(Debug)]
pub(crate) enum AccountError {
    /// The account with this email is already linked to another identity. An admin unlinks it by hand.
    LinkedElsewhere,
    /// The provider has not verified this email, so it may not claim an existing account.
    EmailUnverified,
    Db(ApiError),
}

impl From<mongodb::error::Error> for AccountError {
    fn from(error: mongodb::error::Error) -> Self { Self::Db(error.into()) }
}

/// Finds the provider's user in Zapp (by identity, then by email), or creates them; keeps their email in step with
/// the provider; and makes sure they belong to the company workspace with the role the provider gives them.
/// Returns the user's id and the company workspace's id.
pub(crate) async fn sign_in(db: &Database, company: &Company<'_>, identity: &Identity) -> Result<(String, String), AccountError> {
    let users = db.collection::<Document>("users");
    let email = normalize_email(&identity.email).ok_or(AccountError::Db(ApiError::invalid("The provider sent an invalid email address.")))?;
    let verified = identity.email_verified != Some(false);
    let sso = doc! { "issuer": company.issuer, "subject": &identity.subject };
    let id_of = |user: Document| user.get_str("_id").map(str::to_owned).map_err(|_| AccountError::Db(ApiError::INTERNAL));

    let user_id = if let Some(user) = users.find_one(doc! { "sso.issuer": company.issuer, "sso.subject": &identity.subject }).await? {
        id_of(user)?
    } else if let Some(user) = users.find_one(doc! { "email": &email }).await? {
        if !verified { return Err(AccountError::EmailUnverified); }
        let id = id_of(user)?;
        // The password goes, so it cannot be used if SSO is ever turned off. Matching on `sso` missing means two
        // first sign-ins at once cannot both link the account.
        let linked = users.update_one(
            doc! { "_id": &id, "sso": { "$exists": false } },
            doc! { "$set": { "sso": &sso }, "$unset": { "passwordHash": "" } },
        ).await?;
        if linked.matched_count == 0 { return Err(AccountError::LinkedElsewhere); }
        // Password registration never verified emails, so the account may have been registered by someone else.
        // Whatever they signed in with (sessions, extension sessions, access tokens) ends here.
        db.collection::<Document>("user_sessions").delete_many(doc! { "userId": &id }).await?;
        db.collection::<Document>("api_tokens").delete_many(doc! { "userId": &id }).await?;
        id
    } else {
        let id = ObjectId::new().to_hex();
        let mut user = doc! { "_id": &id, "email": &email, "sso": &sso, "createdAt": DateTime::now() };
        if let Some(name) = &identity.name { user.insert("name", name.chars().take(80).collect::<String>()); }
        match users.insert_one(user).await {
            Ok(_) => id,
            // Someone took the email (or signed in as this identity) a moment ago: let them sign in again.
            Err(error) if duplicate_key(&error) => return Err(AccountError::Db(ApiError::conflict("Sign in again."))),
            Err(error) => return Err(error.into()),
        }
    };

    if verified {
        match users.update_one(doc! { "_id": &user_id, "email": { "$ne": &email } }, doc! { "$set": { "email": &email } }).await {
            Ok(_) => {}
            Err(error) if duplicate_key(&error) => eprintln!("SSO user {user_id}: the provider's new email is used by another account; kept the old one."),
            Err(error) => return Err(error.into()),
        }
    }
    if let Some(name) = &identity.name {
        users.update_one(doc! { "_id": &user_id, "name": { "$exists": false } }, doc! { "$set": { "name": name.chars().take(80).collect::<String>() } }).await?;
    }

    let workspace = company_workspace(db, company).await?;
    let role = if identity.roles.iter().any(|role| role == company.admin_role) { "admin" } else { "member" };
    let members = db.collection::<Document>("workspace_members");
    // An owner made in Zapp is never demoted: the filter skips them, and the upsert then hits the unique member
    // index. An owner made by the promotion below (`ssoOwner`) is only an owner while the provider says admin.
    match members.update_one(
        doc! { "workspaceId": &workspace, "userId": &user_id, "$or": [{ "role": { "$ne": "owner" } }, { "ssoOwner": true }] },
        doc! {
            "$set": { "role": role }, "$unset": { "ssoOwner": "" },
            "$setOnInsert": { "_id": ObjectId::new().to_hex(), "createdAt": DateTime::now() },
        },
    ).upsert(true).await {
        Ok(_) => {}
        Err(error) if duplicate_key(&error) => {}
        Err(error) => return Err(error.into()),
    }
    // Roles and deleting the workspace need an owner, so an admin signing in to a workspace without one becomes it.
    // ponytail: two admins at the same moment can both become owner, until either signs in without the role.
    if role == "admin" && members.find_one(doc! { "workspaceId": &workspace, "role": "owner" }).await?.is_none() {
        members.update_one(doc! { "workspaceId": &workspace, "userId": &user_id }, doc! { "$set": { "role": "owner", "ssoOwner": true } }).await?;
    }
    Ok((user_id, workspace))
}

/// The workspace every SSO user joins, created on the first sign-in. It is found by the issuer, not by name.
async fn company_workspace(db: &Database, company: &Company<'_>) -> Result<String, AccountError> {
    let workspaces = db.collection::<Document>("workspaces");
    let upsert = || workspaces.find_one_and_update(
        doc! { "ssoIssuer": company.issuer },
        doc! { "$setOnInsert": { "_id": ObjectId::new().to_hex(), "name": company.workspace, "createdAt": DateTime::now() } },
    ).upsert(true).return_document(ReturnDocument::After);
    // Two first sign-ins at once: one insert wins the unique index and the other reads it on the retry.
    let workspace = match upsert().await {
        Err(error) if duplicate_key(&error) => upsert().await?,
        other => other?,
    };
    workspace.and_then(|workspace| workspace.get_str("_id").ok().map(str::to_owned)).ok_or(AccountError::Db(ApiError::INTERNAL))
}

#[cfg(test)]
mod tests {
    use mongodb::bson::{Document, doc};

    use super::{AccountError, sign_in};
    use crate::feature::sso::{SsoConfig, token::Identity};

    fn config() -> SsoConfig {
        SsoConfig {
            issuer: "https://sso.test/auth/v1/".into(), client_id: "zapp".into(), client_secret: "s".into(),
            name: "SSO".into(), scopes: "openid email profile".into(), workspace: "SSO".into(), admin_role: "zapp-admin".into(),
        }
    }

    fn identity(subject: &str, email: &str, roles: &[&str]) -> Identity {
        Identity {
            subject: subject.into(), email: email.into(), email_verified: Some(true), name: Some("Ana".into()),
            roles: roles.iter().map(|role| (*role).to_owned()).collect(),
        }
    }

    #[tokio::test]
    #[ignore = "requires an isolated MongoDB database in ZAPP_TEST_MONGODB_URI"]
    async fn sso_accounts_link_create_and_sync_roles() {
        let client = mongodb::Client::with_uri_str(std::env::var("ZAPP_TEST_MONGODB_URI").unwrap()).await.unwrap();
        let db = client.database(&format!("zapp_test_{}", mongodb::bson::oid::ObjectId::new()));
        crate::adapter::mongo::migrate(&db).await.unwrap();
        let (users, members) = (db.collection::<Document>("users"), db.collection::<Document>("workspace_members"));
        let role = |user: String, workspace: String| {
            let members = members.clone();
            async move { members.find_one(doc! { "userId": user, "workspaceId": workspace }).await.unwrap().unwrap().get_str("role").unwrap().to_owned() }
        };
        // A user's own workspace that happens to share the company workspace's name is never joined.
        db.collection::<Document>("workspaces").insert_one(doc! { "_id": "own", "name": "SSO" }).await.unwrap();

        let (user, workspace) = sign_in(&db, &config().company(), &identity("sub-1", "ana@acme.test", &[])).await.unwrap();
        assert_ne!(workspace, "own");
        assert_eq!(users.count_documents(doc! {}).await.unwrap(), 1);
        assert_eq!(role(user.clone(), workspace.clone()).await, "member");
        let company = db.collection::<Document>("workspaces").find_one(doc! { "_id": &workspace }).await.unwrap().unwrap();
        assert_eq!(company.get_str("name"), Ok("SSO"));

        // The first admin to sign in becomes the owner, so someone can manage roles and the workspace in Zapp...
        let (again, same) = sign_in(&db, &config().company(), &identity("sub-1", "ana@acme.test", &["zapp-admin"])).await.unwrap();
        assert_eq!((&again, &same), (&user, &workspace));
        assert_eq!(role(user.clone(), workspace.clone()).await, "owner");
        // ...for as long as the provider says they are an admin: ownership given this way goes with the role.
        sign_in(&db, &config().company(), &identity("sub-1", "ana@acme.test", &[])).await.unwrap();
        assert_eq!(role(user.clone(), workspace.clone()).await, "member");
        // An owner set in Zapp itself keeps ownership whatever the provider's roles say.
        members.update_one(doc! { "userId": &user }, doc! { "$set": { "role": "owner" } }).await.unwrap();
        sign_in(&db, &config().company(), &identity("sub-1", "ana@acme.test", &[])).await.unwrap();
        assert_eq!(role(user.clone(), workspace.clone()).await, "owner");
        // Later admins are admins; losing the role makes them members again.
        let (bob, _) = sign_in(&db, &config().company(), &identity("sub-5", "bob@acme.test", &["zapp-admin"])).await.unwrap();
        assert_eq!(role(bob.clone(), workspace.clone()).await, "admin");
        sign_in(&db, &config().company(), &identity("sub-5", "bob@acme.test", &[])).await.unwrap();
        assert_eq!(role(bob.clone(), workspace.clone()).await, "member");

        // An existing password account is linked by email and loses its password.
        // Whoever registered that email with a password before SSO loses their sessions and tokens with it.
        users.insert_one(doc! { "_id": "old", "email": "old@acme.test", "passwordHash": "x" }).await.unwrap();
        let later = mongodb::bson::DateTime::from_millis(mongodb::bson::DateTime::now().timestamp_millis() + 3_600_000);
        db.collection::<Document>("user_sessions").insert_one(doc! { "_id": "s-old", "userId": "old", "expiresAt": later }).await.unwrap();
        db.collection::<Document>("api_tokens").insert_one(doc! { "_id": "t-old", "userId": "old" }).await.unwrap();
        let (linked, _) = sign_in(&db, &config().company(), &identity("sub-2", "Old@Acme.test", &[])).await.unwrap();
        assert_eq!(linked, "old");
        for collection in ["user_sessions", "api_tokens"] {
            assert_eq!(db.collection::<Document>(collection).count_documents(doc! { "userId": "old" }).await.unwrap(), 0, "{collection}");
        }
        let old = users.find_one(doc! { "_id": "old" }).await.unwrap().unwrap();
        assert!(old.get("passwordHash").is_none());
        assert_eq!(old.get_document("sso").unwrap().get_str("subject"), Ok("sub-2"));

        // ...but never moved to a second identity.
        assert!(matches!(sign_in(&db, &config().company(), &identity("sub-3", "old@acme.test", &[])).await, Err(AccountError::LinkedElsewhere)));

        // An email the provider has not verified does not claim an existing account.
        users.insert_one(doc! { "_id": "pw", "email": "pw@acme.test", "passwordHash": "x" }).await.unwrap();
        let mut unverified = identity("sub-4", "pw@acme.test", &[]);
        unverified.email_verified = Some(false);
        assert!(matches!(sign_in(&db, &config().company(), &unverified).await, Err(AccountError::EmailUnverified)));
        assert!(users.find_one(doc! { "_id": "pw" }).await.unwrap().unwrap().get("passwordHash").is_some());

        // The email follows the provider, unless another account already has the new one.
        sign_in(&db, &config().company(), &identity("sub-1", "ana.new@acme.test", &[])).await.unwrap();
        assert_eq!(users.find_one(doc! { "_id": &user }).await.unwrap().unwrap().get_str("email"), Ok("ana.new@acme.test"));
        sign_in(&db, &config().company(), &identity("sub-1", "pw@acme.test", &[])).await.unwrap();
        assert_eq!(users.find_one(doc! { "_id": &user }).await.unwrap().unwrap().get_str("email"), Ok("ana.new@acme.test"));
        db.drop().await.unwrap();
    }
}
