use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::RwLock;

use super::{SsoConfig, token::{Jwk, parse_jwks}};

/// The provider endpoints this server uses, from its discovery document.
#[derive(Clone, Deserialize)]
pub(crate) struct Discovery {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub jwks_uri: String,
}

/// The HTTP side of OIDC. Discovery and the signing keys are fetched on first use and kept, so a provider that is
/// down does not stop the server from starting; the keys are fetched again when a token names one we do not have.
pub(crate) struct Provider {
    http: reqwest::Client,
    discovery: RwLock<Option<Discovery>>,
    keys: RwLock<(Vec<Jwk>, Option<Instant>)>,
}

impl Provider {
    pub(crate) fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("the HTTP client builds with static settings");
        Self { http, discovery: RwLock::new(None), keys: RwLock::new((Vec::new(), None)) }
    }

    pub(crate) async fn discovery(&self, config: &SsoConfig) -> Result<Discovery, String> {
        if let Some(discovery) = self.discovery.read().await.clone() { return Ok(discovery); }
        let discovery: Discovery = self.get_json(&config.discovery_url()).await
            .and_then(|json| serde_json::from_value(json).map_err(|error| format!("discovery document: {error}")))?;
        // A provider that names another issuer is misconfigured (or not the provider we think).
        if discovery.issuer != config.issuer {
            return Err(format!("the provider's issuer is {:?}, not ZAPP_OIDC_ISSUER {:?}", discovery.issuer, config.issuer));
        }
        *self.discovery.write().await = Some(discovery.clone());
        Ok(discovery)
    }

    /// The provider's signing keys. `refresh` fetches them again, at most once a minute, for a key rotation.
    pub(crate) async fn keys(&self, config: &SsoConfig, refresh: bool) -> Result<Vec<Jwk>, String> {
        {
            let (keys, fetched) = &*self.keys.read().await;
            let recent = fetched.is_some_and(|at| at.elapsed() < Duration::from_secs(60));
            if fetched.is_some() && (!refresh || recent) { return Ok(keys.clone()); }
        }
        let discovery = self.discovery(config).await?;
        let keys = parse_jwks(&self.get_json(&discovery.jwks_uri).await?);
        *self.keys.write().await = (keys.clone(), Some(Instant::now()));
        Ok(keys)
    }

    /// Trades the authorization code for tokens and returns the ID token.
    pub(crate) async fn exchange(&self, config: &SsoConfig, code: &str, verifier: &str, redirect_uri: &str) -> Result<String, String> {
        let discovery = self.discovery(config).await?;
        // client_secret_basic: both parts are form-encoded before Base64 (RFC 6749 §2.3.1).
        let encode = |value: &str| url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>();
        let response = self.http.post(&discovery.token_endpoint)
            .basic_auth(encode(&config.client_id), Some(encode(&config.client_secret)))
            .form(&[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", redirect_uri), ("code_verifier", verifier)])
            .send().await.map_err(|error| format!("token endpoint: {error}"))?;
        let status = response.status();
        let body: Value = response.json().await.map_err(|error| format!("token endpoint answered {status}: {error}"))?;
        if !status.is_success() {
            return Err(format!("token endpoint answered {status}: {}", body.get("error").and_then(Value::as_str).unwrap_or("no error code")));
        }
        body.get("id_token").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| "the token response has no id_token".into())
    }

    async fn get_json(&self, url: &str) -> Result<Value, String> {
        let response = self.http.get(url).send().await.map_err(|error| format!("{url}: {error}"))?;
        if !response.status().is_success() { return Err(format!("{url} answered {}", response.status())); }
        response.json().await.map_err(|error| format!("{url}: {error}"))
    }
}
