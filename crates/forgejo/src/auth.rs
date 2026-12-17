use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use thiserror::Error;
use url::Url;

const AUTH_CONFIG_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("failed to parse auth configuration")]
    Parse(#[from] toml::de::Error),
    #[error("failed to read auth configuration")]
    Io(#[from] std::io::Error),
    #[error("unable to determine configuration directory")]
    MissingConfigDir,
    #[error("invalid host: {0}")]
    InvalidHost(String),
    #[error("unsupported auth configuration version: {0}")]
    UnsupportedVersion(u32),
    #[error("missing active host")]
    MissingHost,
    #[error("missing authentication for {0}")]
    MissingAuthentication(String),
}

#[derive(Debug)]
pub struct AuthStore {
    path: PathBuf,
    config: AuthConfig,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthConfig {
    #[serde(default = "default_auth_version")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_host: Option<String>,
    #[serde(default)]
    pub hosts: BTreeMap<String, HostAuth>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostAuth {
    pub token: String,
}

impl std::fmt::Debug for HostAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostAuth").field("token", &"***").finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct SecretToken(String);

impl SecretToken {
    fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

#[derive(Debug)]
pub struct ResolvedAuth {
    pub host: String,
    pub token: SecretToken,
}

fn default_auth_version() -> u32 {
    AUTH_CONFIG_VERSION
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            version: AUTH_CONFIG_VERSION,
            active_host: None,
            hosts: BTreeMap::new(),
        }
    }
}

fn present(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

pub fn normalize_host(host: &str) -> Result<String, AuthError> {
    let input = host.trim();
    if input.is_empty() {
        return Err(AuthError::InvalidHost(host.to_string()));
    }

    let candidate = if input.contains("://") {
        input.to_string()
    } else {
        format!("https://{input}")
    };

    let parsed = Url::parse(&candidate).map_err(|_| AuthError::InvalidHost(host.to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(AuthError::InvalidHost(host.to_string()));
    }

    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

impl AuthStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            config: AuthConfig::default(),
        }
    }

    pub fn default_path() -> Result<PathBuf, AuthError> {
        dirs::config_dir()
            .map(|dir| dir.join("forgejo-cli").join("auth.toml"))
            .ok_or(AuthError::MissingConfigDir)
    }

    pub fn load_default() -> Result<Self, AuthError> {
        Self::load(Self::default_path()?)
    }

    pub fn load(path: impl Into<PathBuf>) -> Result<Self, AuthError> {
        let path = path.into();
        if !path.exists() {
            return Ok(Self::new(path));
        }

        let contents = fs::read_to_string(&path)?;
        let config: AuthConfig = toml::from_str(&contents)?;
        if config.version != AUTH_CONFIG_VERSION {
            return Err(AuthError::UnsupportedVersion(config.version));
        }

        Ok(Self { path, config })
    }

    pub fn save(&self) -> Result<(), AuthError> {
        let parent = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;

        let contents = toml::to_string_pretty(&self.config).map_err(std::io::Error::other)?;
        let mut file = NamedTempFile::new_in(parent)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.as_file()
                .set_permissions(fs::Permissions::from_mode(0o600))?;
        }

        file.write_all(contents.as_bytes())?;
        file.persist(&self.path).map_err(|error| error.error)?;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn config(&self) -> &AuthConfig {
        &self.config
    }

    pub fn set_host(&mut self, host: &str, token: &str) -> Result<String, AuthError> {
        let host = normalize_host(host)?;
        let token = token.trim();
        if token.is_empty() {
            return Err(AuthError::MissingAuthentication(host));
        }

        self.config.hosts.insert(
            host.clone(),
            HostAuth {
                token: token.to_string(),
            },
        );
        self.config.active_host = Some(host.clone());
        Ok(host)
    }

    pub fn remove_host(&mut self, host: &str) -> Result<(), AuthError> {
        let host = normalize_host(host)?;
        self.config.hosts.remove(&host);
        if self.config.active_host.as_deref() == Some(host.as_str()) {
            self.config.active_host = None;
        }

        Ok(())
    }

    pub fn active_host(&self) -> Option<&str> {
        self.config.active_host.as_deref()
    }
}

pub fn resolve_auth(
    config: &AuthConfig,
    host: Option<&str>,
    token: Option<&str>,
    env_host: Option<&str>,
    env_token: Option<&str>,
) -> Result<ResolvedAuth, AuthError> {
    let host = present(host)
        .or_else(|| present(env_host))
        .or_else(|| present(config.active_host.as_deref()))
        .ok_or(AuthError::MissingHost)?;
    let host = normalize_host(host)?;
    let token = present(token)
        .or_else(|| present(env_token))
        .map(str::to_string)
        .or_else(|| {
            config
                .hosts
                .get(&host)
                .map(|host_auth| host_auth.token.clone())
                .filter(|token| !token.trim().is_empty())
        })
        .ok_or(AuthError::MissingAuthentication(host.clone()))?;

    Ok(ResolvedAuth {
        host,
        token: SecretToken::new(token.trim().to_string()),
    })
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn normalizes_host_forms() {
        assert_eq!(
            normalize_host("codeberg.org").unwrap(),
            "https://codeberg.org"
        );
        assert_eq!(
            normalize_host("https://codeberg.org/").unwrap(),
            "https://codeberg.org"
        );
        assert_eq!(
            normalize_host("http://localhost:3000/").unwrap(),
            "http://localhost:3000"
        );
        assert!(normalize_host("").is_err());
        assert!(normalize_host("https://user@codeberg.org").is_err());
    }

    #[test]
    fn auth_config_round_trips_multiple_hosts() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("auth.toml");
        let mut store = AuthStore::new(&path);
        store.set_host("codeberg.org", "first-token").unwrap();
        store
            .set_host("http://localhost:3000", "second-token")
            .unwrap();
        store.save().unwrap();

        let loaded = AuthStore::load(&path).unwrap();
        let hosts = &loaded.config.hosts;
        assert_eq!(hosts.len(), 2);
        assert_eq!(
            hosts.get("https://codeberg.org").unwrap().token,
            "first-token"
        );
        assert_eq!(
            hosts.get("http://localhost:3000").unwrap().token,
            "second-token"
        );
        assert_eq!(loaded.active_host(), Some("http://localhost:3000"));
        assert_eq!(
            format!("{:?}", hosts.get("https://codeberg.org").unwrap()),
            "HostAuth { token: \"***\" }"
        );
    }

    #[cfg(unix)]
    #[test]
    fn auth_save_replaces_an_existing_file_with_private_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().unwrap();
        let path = dir.path().join("auth.toml");
        let mut store = AuthStore::new(&path);
        store.save().unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let original = fs::read_to_string(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let linked_path = dir.path().join("previous-auth.toml");
        fs::hard_link(&path, &linked_path).unwrap();

        store.set_host("forgejo.example", "fixture-token").unwrap();
        store.save().unwrap();

        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(AuthStore::load(&path).unwrap().config(), store.config());
        assert_eq!(fs::read_to_string(linked_path).unwrap(), original);
    }

    #[test]
    fn resolution_uses_flag_env_then_store_precedence() {
        let mut store = AuthStore::new("auth.toml");
        store.set_host("stored.example", "stored-token").unwrap();
        store.set_host("codeberg.org", "stored-token").unwrap();

        let resolved = resolve_auth(
            store.config(),
            Some("codeberg.org"),
            Some("flag-token"),
            Some("env.example"),
            Some("env-token"),
        )
        .unwrap();
        assert_eq!(resolved.host, "https://codeberg.org");
        assert_eq!(resolved.token.as_str(), "flag-token");

        let resolved = resolve_auth(
            store.config(),
            Some("codeberg.org"),
            None,
            Some("env.example"),
            Some("env-token"),
        )
        .unwrap();
        assert_eq!(resolved.host, "https://codeberg.org");
        assert_eq!(resolved.token.as_str(), "env-token");

        let resolved =
            resolve_auth(store.config(), Some("codeberg.org"), None, None, None).unwrap();
        assert_eq!(resolved.host, "https://codeberg.org");
        assert_eq!(resolved.token.as_str(), "stored-token");

        let resolved = resolve_auth(
            store.config(),
            None,
            None,
            Some("env.example"),
            Some("env-token"),
        )
        .unwrap();
        assert_eq!(resolved.host, "https://env.example");
        assert_eq!(resolved.token.as_str(), "env-token");
    }

    #[test]
    fn resolution_requires_host_and_token() {
        let config = AuthConfig::default();
        assert!(matches!(
            resolve_auth(&config, None, Some("token"), None, None),
            Err(AuthError::MissingHost)
        ));
        assert!(matches!(
            resolve_auth(&config, Some("codeberg.org"), None, None, None),
            Err(AuthError::MissingAuthentication(_))
        ));
    }

    #[test]
    fn logout_removes_host_and_active_marker() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("auth.toml");
        let mut store = AuthStore::new(&path);
        store.set_host("codeberg.org", "token").unwrap();
        store.remove_host("codeberg.org").unwrap();

        assert!(store.config.hosts.is_empty());
        assert_eq!(store.active_host(), None);
        assert!(matches!(
            resolve_auth(store.config(), None, None, None, None),
            Err(AuthError::MissingHost)
        ));
    }
}
