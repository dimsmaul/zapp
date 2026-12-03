use url::Url;

/// Sign-in through the company's OIDC provider. Set `ZAPP_OIDC_ISSUER` and password sign-in, registration and
/// invitations turn off; leave it unset and nothing changes.
#[derive(Clone, Debug)]
pub struct SsoConfig {
    /// Exactly as the provider states it (a trailing slash included), since `iss` is compared as-is.
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    /// Shown on the sign-in button.
    pub name: String,
    pub scopes: String,
    /// The company workspace every SSO user joins.
    pub workspace: String,
    /// The provider role that makes a user an admin of that workspace.
    pub admin_role: String,
}

impl SsoConfig {
    /// `Ok(None)` when SSO is not configured. A half-set configuration is an error, so the server refuses to start
    /// rather than quietly falling back to password sign-in.
    pub fn from_env() -> Result<Option<Self>, String> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let get = |key: &str| get(key).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty());
        let Some(issuer) = get("ZAPP_OIDC_ISSUER") else { return Ok(None) };
        let url = Url::parse(&issuer).map_err(|_| "ZAPP_OIDC_ISSUER must be a URL.".to_owned())?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1"));
        if url.scheme() != "https" && !(url.scheme() == "http" && local) {
            return Err("ZAPP_OIDC_ISSUER must use https (http is only allowed for localhost).".into());
        }
        let required = |key: &str| get(key).ok_or_else(|| format!("ZAPP_OIDC_ISSUER is set, so {key} is required too."));
        let client_id = required("ZAPP_OIDC_CLIENT_ID")?;
        let client_secret = required("ZAPP_OIDC_CLIENT_SECRET")?;
        let name = get("ZAPP_OIDC_NAME").unwrap_or_else(|| "SSO".into());
        Ok(Some(Self {
            issuer, client_id, client_secret,
            scopes: get("ZAPP_OIDC_SCOPES").unwrap_or_else(|| "openid email profile".into()),
            workspace: get("ZAPP_OIDC_WORKSPACE").unwrap_or_else(|| name.clone()),
            admin_role: get("ZAPP_OIDC_ADMIN_ROLE").unwrap_or_else(|| "zapp-admin".into()),
            name,
        }))
    }

    pub(crate) fn discovery_url(&self) -> String {
        format!("{}/.well-known/openid-configuration", self.issuer.trim_end_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::SsoConfig;

    fn lookup<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| vars.iter().find(|(name, _)| *name == key).map(|(_, value)| (*value).to_owned())
    }

    #[test]
    fn no_issuer_means_sso_is_off() {
        assert!(SsoConfig::from_lookup(lookup(&[])).unwrap().is_none());
    }

    #[test]
    fn a_half_set_configuration_refuses_to_start() {
        let error = SsoConfig::from_lookup(lookup(&[("ZAPP_OIDC_ISSUER", "https://sso.test/")])).unwrap_err();
        assert!(error.contains("ZAPP_OIDC_CLIENT_ID"), "{error}");
    }

    #[test]
    fn defaults() {
        let config = SsoConfig::from_lookup(lookup(&[
            ("ZAPP_OIDC_ISSUER", "https://sso.test/auth/v1/"),
            ("ZAPP_OIDC_CLIENT_ID", "zapp"),
            ("ZAPP_OIDC_CLIENT_SECRET", "s"),
        ])).unwrap().unwrap();
        // Kept exactly: Rauthy's issuer ends with a slash and `iss` is compared as-is.
        assert_eq!(config.issuer, "https://sso.test/auth/v1/");
        assert_eq!(config.name, "SSO");
        assert_eq!(config.scopes, "openid email profile");
        assert_eq!(config.workspace, "SSO");
        assert_eq!(config.admin_role, "zapp-admin");
        assert_eq!(config.discovery_url(), "https://sso.test/auth/v1/.well-known/openid-configuration");
    }

    #[test]
    fn plain_http_only_for_localhost() {
        let config = |issuer: &'static str| SsoConfig::from_lookup(lookup(Box::leak(Box::new([
            ("ZAPP_OIDC_ISSUER", issuer), ("ZAPP_OIDC_CLIENT_ID", "zapp"), ("ZAPP_OIDC_CLIENT_SECRET", "s"),
        ]))));
        assert!(config("http://sso.test").is_err());
        assert!(config("http://localhost:8081/realms/z").unwrap().is_some());
        assert!(config("http://127.0.0.1:8081").unwrap().is_some());
    }
}
