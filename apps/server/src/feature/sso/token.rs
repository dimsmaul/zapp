use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// One of the provider's RSA signing keys, from its JWKS.
#[derive(Clone, Debug)]
pub(crate) struct Jwk {
    pub kid: String,
    pub n: Vec<u8>,
    pub e: Vec<u8>,
}

/// Who the provider says signed in.
#[derive(Debug)]
pub(crate) struct Identity {
    pub subject: String,
    pub email: String,
    pub email_verified: Option<bool>,
    pub name: Option<String>,
    pub roles: Vec<String>,
}

#[derive(Debug)]
pub(crate) enum TokenError {
    /// Signed with a key this server has not fetched yet: fetch the JWKS again and retry once.
    UnknownKey(String),
    Invalid(&'static str),
}

impl std::fmt::Display for TokenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownKey(kid) => write!(f, "signed with unknown key {kid:?}"),
            Self::Invalid(why) => write!(f, "invalid {why}"),
        }
    }
}

/// The RSA keys in a JWKS document. Other key types are skipped.
pub(crate) fn parse_jwks(jwks: &Value) -> Vec<Jwk> {
    let decode = |value: &Value| value.as_str().and_then(|text| URL_SAFE_NO_PAD.decode(text).ok());
    jwks.get("keys").and_then(Value::as_array).into_iter().flatten().filter_map(|key| {
        if key.get("kty")?.as_str()? != "RSA" { return None; }
        Some(Jwk { kid: key.get("kid")?.as_str()?.to_owned(), n: decode(key.get("n")?)?, e: decode(key.get("e")?)? })
    }).collect()
}

/// Checks an ID token's RS256 signature against the provider's keys, then its issuer, audience, expiry (a minute of
/// clock skew allowed) and nonce. Only RS256 is accepted; any other `alg`, `none` included, is rejected.
pub(crate) fn verify_id_token(token: &str, keys: &[Jwk], issuer: &str, client_id: &str, nonce: &str, now_secs: i64) -> Result<Identity, TokenError> {
    use TokenError::Invalid;
    let mut parts = token.split('.');
    let (Some(header), Some(payload), Some(signature), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Err(Invalid("not a JWT"));
    };
    let json = |part: &str| URL_SAFE_NO_PAD.decode(part).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let header = json(header).ok_or(Invalid("bad header"))?;
    if header.get("alg").and_then(Value::as_str) != Some("RS256") { return Err(Invalid("alg")); }
    let kid = header.get("kid").and_then(Value::as_str).unwrap_or_default();
    // A provider with a single key may leave `kid` out.
    let key = keys.iter().find(|key| key.kid == kid || (kid.is_empty() && keys.len() == 1))
        .ok_or_else(|| TokenError::UnknownKey(kid.to_owned()))?;
    let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| Invalid("bad signature"))?;
    let signed = &token[..token.len() - token.rsplit('.').next().unwrap_or_default().len() - 1];
    RsaPublicKeyComponents { n: &key.n, e: &key.e }
        .verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &signature)
        .map_err(|_| Invalid("signature"))?;

    let claims = json(payload).ok_or(Invalid("bad payload"))?;
    let text = |key: &str| claims.get(key).and_then(Value::as_str).filter(|value| !value.is_empty());
    if text("iss") != Some(issuer) { return Err(Invalid("iss")); }
    let audience = match claims.get("aud") {
        Some(Value::String(aud)) => aud == client_id,
        Some(Value::Array(auds)) => auds.iter().any(|aud| aud.as_str() == Some(client_id)),
        _ => false,
    };
    if !audience { return Err(Invalid("aud")); }
    if claims.get("exp").and_then(Value::as_i64).is_none_or(|exp| exp <= now_secs - 60) { return Err(Invalid("exp")); }
    if text("nonce") != Some(nonce) { return Err(Invalid("nonce")); }
    let strings = |value: Option<&Value>| value.and_then(Value::as_array).into_iter().flatten()
        .filter_map(|role| role.as_str().map(str::to_owned)).collect::<Vec<_>>();
    let mut roles = strings(claims.pointer("/realm_access/roles"));
    roles.extend(strings(claims.get("resource_access").and_then(|access| access.get(client_id)).and_then(|client| client.get("roles"))));
    roles.extend(strings(claims.get("roles")));
    roles.dedup();
    Ok(Identity {
        subject: text("sub").ok_or(Invalid("sub"))?.to_owned(),
        email: text("email").ok_or(Invalid("email"))?.to_owned(),
        email_verified: claims.get("email_verified").and_then(Value::as_bool),
        name: text("name").map(str::to_owned),
        roles,
    })
}

/// The S256 PKCE challenge for a verifier (RFC 7636).
pub(crate) fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Where to send the browser after signing in: a path on this site, or `/`. Never another origin
/// (`//host`, `/\host`, or an absolute URL), so the sign-in button is not an open redirect.
pub(crate) fn safe_return(path: Option<&str>) -> String {
    match path {
        Some(path) if path.starts_with('/') && !path.starts_with("//") && !path.starts_with("/\\") && path.len() <= 2048
            && !path.chars().any(char::is_control) => path.to_owned(),
        _ => "/".to_owned(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use ring::{rand::SystemRandom, signature::{RSA_PKCS1_SHA256, RsaKeyPair}};
    use serde_json::{Value, json};

    use super::{Jwk, TokenError, pkce_challenge, safe_return, verify_id_token};

    const KEY: &[u8] = include_bytes!("../../../tests/fixtures/oidc-test-key.pk8");
    const ISSUER: &str = "https://sso.test/auth/v1/";
    const NOW: i64 = 1_800_000_000;

    fn key() -> (RsaKeyPair, Jwk) {
        let pair = RsaKeyPair::from_pkcs8(KEY).unwrap();
        let public = ring::rsa::PublicKeyComponents::<Vec<u8>>::from(pair.public());
        (pair, Jwk { kid: "k1".into(), n: public.n, e: public.e })
    }

    fn sign(header: Value, claims: Value) -> String {
        let (pair, _) = key();
        let input = format!("{}.{}", URL_SAFE_NO_PAD.encode(header.to_string()), URL_SAFE_NO_PAD.encode(claims.to_string()));
        let mut signature = vec![0; pair.public().modulus_len()];
        pair.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), input.as_bytes(), &mut signature).unwrap();
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature))
    }

    fn claims() -> Value {
        json!({
            "iss": ISSUER, "aud": "zapp", "sub": "user-1", "exp": NOW + 300, "nonce": "n1",
            "email": "Ana@Acme.test", "email_verified": true, "name": "Ana",
            "realm_access": { "roles": ["zapp-admin"] },
            "resource_access": { "zapp": { "roles": ["viewer"] }, "other": { "roles": ["ignored"] } },
        })
    }

    fn verify(token: &str) -> Result<super::Identity, TokenError> {
        verify_id_token(token, &[key().1], ISSUER, "zapp", "n1", NOW)
    }

    #[test]
    fn accepts_a_valid_token() {
        let identity = verify(&sign(json!({ "alg": "RS256", "kid": "k1" }), claims())).unwrap();
        assert_eq!(identity.subject, "user-1");
        assert_eq!(identity.email, "Ana@Acme.test");
        assert_eq!(identity.email_verified, Some(true));
        assert_eq!(identity.name.as_deref(), Some("Ana"));
        assert_eq!(identity.roles, ["zapp-admin", "viewer"]);
        // Rauthy puts roles in a top-level claim, and `aud` may be a list.
        let mut rauthy = claims();
        rauthy["roles"] = json!(["zapp-admin"]);
        rauthy["aud"] = json!(["zapp", "account"]);
        rauthy.as_object_mut().unwrap().remove("realm_access");
        rauthy.as_object_mut().unwrap().remove("resource_access");
        assert_eq!(verify(&sign(json!({ "alg": "RS256", "kid": "k1" }), rauthy)).unwrap().roles, ["zapp-admin"]);
    }

    #[test]
    fn rejects() {
        let header = json!({ "alg": "RS256", "kid": "k1" });
        let with = |key: &str, value: Value| {
            let mut claims = claims();
            claims[key] = value;
            sign(header.clone(), claims)
        };
        for (case, token) in [
            ("aud", with("aud", json!("someone-else"))),
            ("iss", with("iss", json!("https://sso.test/auth/v1"))),
            ("nonce", with("nonce", json!("n2"))),
            ("exp", with("exp", json!(NOW - 120))),
            ("sub", with("sub", json!(""))),
            ("email", with("email", json!(null))),
            ("alg", sign(json!({ "alg": "none", "kid": "k1" }), claims())),
        ] {
            assert!(matches!(verify(&token), Err(TokenError::Invalid(_))), "{case}");
        }
        // Another user's claims under this token's signature.
        let (token, other) = (sign(header.clone(), claims()), with("sub", json!("user-2")));
        let mut parts: Vec<&str> = token.split('.').collect();
        parts[1] = other.split('.').nth(1).unwrap();
        assert!(matches!(verify(&parts.join(".")), Err(TokenError::Invalid(_))), "tampered payload");
        assert!(matches!(verify(&sign(json!({ "alg": "RS256", "kid": "k9" }), claims())), Err(TokenError::UnknownKey(kid)) if kid == "k9"));
    }

    #[test]
    fn pkce_matches_rfc_7636() {
        assert_eq!(pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn return_paths_stay_on_this_site() {
        assert_eq!(safe_return(Some("/login?ref=extension&state=a")), "/login?ref=extension&state=a");
        for unsafe_path in [None, Some("//evil.test"), Some("https://evil.test"), Some("/\\evil.test"), Some("login"), Some(""), Some("/a\r\nSet-Cookie: x=1")] {
            assert_eq!(safe_return(unsafe_path), "/", "{unsafe_path:?}");
        }
    }
}
