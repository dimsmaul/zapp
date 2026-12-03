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
    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let get = |key: &str| get(key).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty());
        let Some(issuer) = get("ZAPP_OIDC_ISSUER") else { return Ok(None) };
        check_url("ZAPP_OIDC_ISSUER", &issuer)?;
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

    pub(crate) fn company(&self) -> Company<'_> {
        Company { issuer: &self.issuer, workspace: &self.workspace, admin_role: &self.admin_role }
    }
}

/// Sign-in through Ory Kratos, on Zapp's own pages. Set `ZAPP_KRATOS_PUBLIC_URL` and password sign-in, registration
/// and invitations in Zapp turn off, as with OIDC.
#[derive(Clone, Debug)]
pub struct KratosConfig {
    /// Kratos' public API, without a trailing slash.
    pub public_url: String,
    pub workspace: String,
    /// The value in the identity's `metadata_public.roles` that makes someone an admin.
    pub admin_role: String,
}

impl KratosConfig {
    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let get = |key: &str| get(key).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty());
        let Some(public_url) = get("ZAPP_KRATOS_PUBLIC_URL") else { return Ok(None) };
        check_url("ZAPP_KRATOS_PUBLIC_URL", &public_url)?;
        Ok(Some(Self {
            public_url: public_url.trim_end_matches('/').to_owned(),
            workspace: get("ZAPP_KRATOS_WORKSPACE").unwrap_or_else(|| "Zapp".into()),
            admin_role: get("ZAPP_KRATOS_ADMIN_ROLE").unwrap_or_else(|| "zapp-admin".into()),
        }))
    }

    pub(crate) fn company(&self) -> Company<'_> {
        Company { issuer: &self.public_url, workspace: &self.workspace, admin_role: &self.admin_role }
    }
}

/// Where sign-in happens when it is not Zapp's own passwords. One at a time.
#[derive(Clone, Debug)]
pub enum External {
    Oidc(SsoConfig),
    Kratos(KratosConfig),
}

impl From<SsoConfig> for External {
    fn from(config: SsoConfig) -> Self { Self::Oidc(config) }
}

impl From<KratosConfig> for External {
    fn from(config: KratosConfig) -> Self { Self::Kratos(config) }
}

impl External {
    /// `Ok(None)` when neither is configured. Both at once, or either half-set, stops the server.
    pub fn from_env() -> Result<Option<Self>, String> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        match (SsoConfig::from_lookup(&get)?, KratosConfig::from_lookup(&get)?) {
            (Some(_), Some(_)) => Err("Set either ZAPP_OIDC_ISSUER or ZAPP_KRATOS_PUBLIC_URL, not both.".into()),
            (Some(oidc), None) => Ok(Some(oidc.into())),
            (None, Some(kratos)) => Ok(Some(kratos.into())),
            (None, None) => Ok(None),
        }
    }
}

/// What account linking needs from either provider: whose identities these are, the company workspace, and the
/// role that makes an admin.
pub(crate) struct Company<'a> {
    pub issuer: &'a str,
    pub workspace: &'a str,
    pub admin_role: &'a str,
}

fn check_url(name: &str, value: &str) -> Result<(), String> {
    let url = Url::parse(value).map_err(|_| format!("{name} must be a URL."))?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1"));
    if url.scheme() != "https" && !(url.scheme() == "http" && local) {
        return Err(format!("{name} must use https (http is only allowed for localhost)."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{External, KratosConfig, SsoConfig};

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
    fn kratos_configuration() {
        assert!(KratosConfig::from_lookup(lookup(&[])).unwrap().is_none());
        let config = KratosConfig::from_lookup(lookup(&[("ZAPP_KRATOS_PUBLIC_URL", "https://sso.test/")])).unwrap().unwrap();
        assert_eq!((config.public_url.as_str(), config.workspace.as_str(), config.admin_role.as_str()), ("https://sso.test", "Zapp", "zapp-admin"));
        assert!(KratosConfig::from_lookup(lookup(&[("ZAPP_KRATOS_PUBLIC_URL", "http://sso.test")])).is_err());
    }

    #[test]
    fn one_sign_in_provider_at_a_time() {
        let both = [
            ("ZAPP_OIDC_ISSUER", "https://sso.test/"), ("ZAPP_OIDC_CLIENT_ID", "zapp"), ("ZAPP_OIDC_CLIENT_SECRET", "s"),
            ("ZAPP_KRATOS_PUBLIC_URL", "https://kratos.test"),
        ];
        assert!(External::from_lookup(lookup(&both)).is_err());
        assert!(matches!(External::from_lookup(lookup(&both[..3])), Ok(Some(External::Oidc(_)))));
        assert!(matches!(External::from_lookup(lookup(&both[3..])), Ok(Some(External::Kratos(_)))));
        assert!(External::from_lookup(lookup(&[])).unwrap().is_none());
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
