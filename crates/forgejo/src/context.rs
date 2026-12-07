use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::auth::normalize_host;

#[derive(Debug, Error)]
pub enum ContextError {
    #[error("invalid host: {0}")]
    InvalidHost(String),
    #[error("invalid repository: {0}")]
    InvalidRepository(String),
    #[error("invalid remote URL: {0}")]
    InvalidRemote(String),
    #[error("Git command failed: {0}")]
    Git(String),
    #[error("remote {0} was not found")]
    UnknownRemote(String),
    #[error("could not determine the repository host; use --host")]
    MissingHost,
    #[error("could not determine the repository context")]
    MissingContext,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryContext {
    pub host: String,
    pub owner: String,
    pub repo: String,
}

impl RepositoryContext {
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgejoRemote {
    pub host: String,
    pub owner: String,
    pub repo: String,
}

impl ForgejoRemote {
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}

impl From<ForgejoRemote> for RepositoryContext {
    fn from(remote: ForgejoRemote) -> Self {
        Self {
            host: remote.host,
            owner: remote.owner,
            repo: remote.repo,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRemote {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Default, Clone)]
pub struct ContextOptions<'a> {
    pub repo: Option<&'a str>,
    pub host: Option<&'a str>,
    pub remote: Option<&'a str>,
    pub env_host: Option<&'a str>,
    pub active_host: Option<&'a str>,
}

pub trait RemoteProvider {
    fn remotes(&self, cwd: &Path) -> Result<Vec<GitRemote>, ContextError>;
}

#[derive(Debug, Default)]
pub struct GitRemoteProvider;

impl RemoteProvider for GitRemoteProvider {
    fn remotes(&self, cwd: &Path) -> Result<Vec<GitRemote>, ContextError> {
        let output = Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(["remote", "-v"])
            .output()
            .map_err(|error| ContextError::Git(error.to_string()))?;

        if !output.status.success() {
            return Err(ContextError::Git(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut remotes = Vec::new();
        for line in stdout.lines() {
            if let Some((name, url)) = line
                .split_once('\t')
                .filter(|(_, url)| url.ends_with(" (fetch)"))
            {
                remotes.push(GitRemote {
                    name: name.to_string(),
                    url: url.trim_end_matches(" (fetch)").to_string(),
                });
            }
        }

        Ok(remotes)
    }
}

fn parse_host_path(
    host: &str,
    path: &str,
    original_url: &str,
) -> Result<ForgejoRemote, ContextError> {
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.len() < 2 {
        return Err(ContextError::InvalidRemote(original_url.to_string()));
    }

    let repo = segments
        .last()
        .expect("segments was checked to contain at least two items")
        .to_string();
    let owner = segments[..segments.len() - 1].join("/");

    Ok(ForgejoRemote {
        host: host.to_string(),
        owner,
        repo,
    })
}

fn scp_like_host_and_path(url: &str) -> Option<(&str, &str)> {
    let colon_index = url.find(':')?;
    let authority = &url[..colon_index];
    let path = &url[colon_index + 1..];

    if authority.contains("://") {
        return None;
    }

    let host = match authority.rsplit_once('@') {
        Some((_, host)) => host,
        None => authority,
    };

    if host.is_empty() || host.contains('/') {
        return None;
    }

    Some((host, path))
}

fn normalize_context_host(host: &str) -> Result<String, ContextError> {
    normalize_host(host).map_err(|_| ContextError::InvalidHost(host.to_string()))
}

pub fn parse_remote_url(url: &str) -> Result<ForgejoRemote, ContextError> {
    let trimmed = url.trim();

    if !trimmed.contains("://")
        && let Some((host, path)) = scp_like_host_and_path(trimmed)
    {
        let host = normalize_context_host(&format!("https://{host}"))?;
        return parse_host_path(&host, path, trimmed);
    }

    let parsed =
        url::Url::parse(trimmed).map_err(|_| ContextError::InvalidRemote(trimmed.to_string()))?;
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(ContextError::InvalidRemote(trimmed.to_string()));
    }

    let host = match parsed.scheme() {
        "http" | "https" => {
            let mut authority = parsed
                .host_str()
                .ok_or_else(|| ContextError::InvalidRemote(trimmed.to_string()))?
                .to_string();
            if let Some(port) = parsed.port() {
                authority.push_str(&format!(":{port}"));
            }
            normalize_context_host(&format!("{}://{}", parsed.scheme(), authority))?
        }
        "ssh" | "git" => normalize_context_host(&format!(
            "https://{}",
            parsed
                .host_str()
                .ok_or_else(|| ContextError::InvalidRemote(trimmed.to_string()))?
        ))?,
        _ => return Err(ContextError::InvalidRemote(trimmed.to_string())),
    };

    parse_host_path(&host, parsed.path(), trimmed)
}

pub fn parse_repo_slug(slug: &str) -> Result<(String, String), ContextError> {
    if slug.trim().contains("://") {
        return Err(ContextError::InvalidRepository(slug.to_string()));
    }

    let trimmed = slug.trim().trim_end_matches('/');
    let trimmed = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    let segments: Vec<&str> = trimmed
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.len() < 2 {
        return Err(ContextError::InvalidRepository(slug.to_string()));
    }

    let repo = segments
        .last()
        .expect("segments was checked to contain at least two items")
        .to_string();
    let owner = segments[..segments.len() - 1].join("/");
    Ok((owner, repo))
}

fn choose_remote_context<'a>(
    remotes: &'a [GitRemote],
    selected_remote: Option<&str>,
) -> Result<Option<&'a GitRemote>, ContextError> {
    if let Some(selected_remote) = selected_remote {
        let selected = remotes
            .iter()
            .find(|remote| remote.name == selected_remote)
            .ok_or_else(|| ContextError::UnknownRemote(selected_remote.to_string()))?;
        return Ok(Some(selected));
    }

    Ok(remotes
        .iter()
        .find(|remote| remote.name == "origin")
        .or_else(|| remotes.first()))
}

pub fn resolve_repo_context(
    options: &ContextOptions<'_>,
    provider: &dyn RemoteProvider,
    cwd: &Path,
) -> Result<RepositoryContext, ContextError> {
    // Explicit repository slugs can be resolved without Git. Git is needed only
    // when the CLI must infer the host, repository, or a named remote.
    if let Some(explicit_repo) = options.repo {
        if let Some(explicit_host) = options.host {
            let host = normalize_context_host(explicit_host)?;
            let (owner, repo) = parse_repo_slug(explicit_repo)?;
            return Ok(RepositoryContext { host, owner, repo });
        }

        if let Some(host) = options.env_host.or(options.active_host) {
            let host = normalize_context_host(host)?;
            let (owner, repo) = parse_repo_slug(explicit_repo)?;
            return Ok(RepositoryContext { host, owner, repo });
        }
    }

    let remotes = provider.remotes(cwd)?;
    let selected_remote = choose_remote_context(&remotes, options.remote)?;
    let selected_context = selected_remote.and_then(|remote| parse_remote_url(&remote.url).ok());
    let matching_repo = options
        .repo
        .map(|explicit_repo| {
            remotes
                .iter()
                .filter_map(|remote| parse_remote_url(&remote.url).ok())
                .find(|remote| {
                    remote.full_name()
                        == parse_repo_slug(explicit_repo)
                            .map(|(owner, repo)| format!("{owner}/{repo}"))
                            .unwrap_or_default()
                })
        })
        .unwrap_or_default();

    if let Some(explicit_repo) = options.repo {
        if let Some(context) = matching_repo {
            return Ok(context.into());
        }

        let host = options
            .env_host
            .or(options.active_host)
            .ok_or(ContextError::MissingHost)?;
        let host = normalize_context_host(host)?;
        let (owner, repo) = parse_repo_slug(explicit_repo)?;
        return Ok(RepositoryContext { host, owner, repo });
    }

    if let Some(explicit_host) = options.host {
        let host = normalize_context_host(explicit_host)?;
        let context = selected_context
            .or(matching_repo)
            .or_else(|| {
                remotes
                    .iter()
                    .filter_map(|remote| parse_remote_url(&remote.url).ok())
                    .find(|remote| remote.host == host)
            })
            .ok_or(ContextError::MissingContext)?;
        return Ok(RepositoryContext {
            host,
            owner: context.owner,
            repo: context.repo,
        });
    }

    let matching_active_host = options
        .env_host
        .or(options.active_host)
        .and_then(|host| normalize_host(host).ok())
        .and_then(|host| {
            remotes
                .iter()
                .filter_map(|remote| parse_remote_url(&remote.url).ok())
                .find(|remote| remote.host == host)
        });
    let context = if options.remote.is_some() {
        selected_context.clone()
    } else {
        matching_active_host
    }
    .or(selected_context)
    .or(matching_repo)
    .ok_or(ContextError::MissingContext)?;

    Ok(context.into())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[derive(Default)]
    struct MockRemoteProvider {
        remotes: HashMap<String, String>,
    }

    impl RemoteProvider for MockRemoteProvider {
        fn remotes(&self, _cwd: &Path) -> Result<Vec<GitRemote>, ContextError> {
            let mut remotes: Vec<GitRemote> = self
                .remotes
                .iter()
                .map(|(name, url)| GitRemote {
                    name: name.clone(),
                    url: url.clone(),
                })
                .collect();
            remotes.sort_by(|left, right| left.name.cmp(&right.name));
            Ok(remotes)
        }
    }

    struct PanicRemoteProvider;

    impl RemoteProvider for PanicRemoteProvider {
        fn remotes(&self, _cwd: &Path) -> Result<Vec<GitRemote>, ContextError> {
            panic!("Git must not be used when repository and host are explicit")
        }
    }

    #[test]
    fn does_not_call_git_when_repo_and_host_are_explicit() {
        let options = ContextOptions {
            repo: Some("group/subgroup/repo"),
            host: Some("https://codeberg.org"),
            ..Default::default()
        };

        let context = resolve_repo_context(&options, &PanicRemoteProvider, Path::new(".")).unwrap();
        assert_eq!(context.host, "https://codeberg.org");
        assert_eq!(context.full_name(), "group/subgroup/repo");
    }

    #[test]
    fn does_not_call_git_when_repo_and_active_host_are_explicit() {
        let options = ContextOptions {
            repo: Some("group/subgroup/repo"),
            active_host: Some("https://codeberg.org"),
            ..Default::default()
        };

        let context = resolve_repo_context(&options, &PanicRemoteProvider, Path::new(".")).unwrap();
        assert_eq!(context.host, "https://codeberg.org");
        assert_eq!(context.full_name(), "group/subgroup/repo");
    }

    #[test]
    fn parses_ssh_urls_with_nested_groups() {
        let context = parse_remote_url("git@codeberg.org:group/subgroup/repo.git").unwrap();
        assert_eq!(context.host, "https://codeberg.org");
        assert_eq!(context.owner, "group/subgroup");
        assert_eq!(context.repo, "repo");

        let context =
            parse_remote_url("ssh://git@codeberg.org:22/group/subgroup/repo.git").unwrap();
        assert_eq!(context.host, "https://codeberg.org");
        assert_eq!(context.owner, "group/subgroup");
        assert_eq!(context.repo, "repo");
    }

    #[test]
    fn parses_https_urls_with_ports_and_nested_groups() {
        let context =
            parse_remote_url("https://forgejo.example:8443/group/subgroup/repo.git").unwrap();
        assert_eq!(context.host, "https://forgejo.example:8443");
        assert_eq!(context.owner, "group/subgroup");
        assert_eq!(context.repo, "repo");

        let context = parse_remote_url("https://forgejo.example/owner/repo/").unwrap();
        assert_eq!(context.host, "https://forgejo.example");
        assert_eq!(context.owner, "owner");
        assert_eq!(context.repo, "repo");
    }

    #[test]
    fn parses_local_http_urls() {
        let context = parse_remote_url("http://localhost:3000/owner/repo.git").unwrap();
        assert_eq!(context.host, "http://localhost:3000");
        assert_eq!(context.owner, "owner");
        assert_eq!(context.repo, "repo");
    }

    #[test]
    fn rejects_invalid_remotes_and_slugs() {
        assert!(parse_remote_url("https://codeberg.org/only-owner").is_err());
        assert!(parse_remote_url("https://codeberg.org/owner/repo?query=1").is_err());
        assert!(parse_repo_slug("owner").is_err());
        assert!(parse_repo_slug("https://codeberg.org/owner/repo").is_err());
    }

    #[test]
    fn parses_nested_repository_slugs() {
        let (owner, repo) = parse_repo_slug("group/subgroup/repo.git").unwrap();
        assert_eq!(owner, "group/subgroup");
        assert_eq!(repo, "repo");
    }

    #[test]
    fn uses_origin_from_git_remotes() {
        let provider = MockRemoteProvider {
            remotes: HashMap::from([
                (
                    "fork".to_string(),
                    "https://other.example/fork-user/repo.git".to_string(),
                ),
                (
                    "origin".to_string(),
                    "git@codeberg.org:group/repo.git".to_string(),
                ),
            ]),
        };
        let context =
            resolve_repo_context(&ContextOptions::default(), &provider, Path::new(".")).unwrap();

        assert_eq!(context.host, "https://codeberg.org");
        assert_eq!(context.full_name(), "group/repo");
    }

    #[test]
    fn uses_selected_remote() {
        let provider = MockRemoteProvider {
            remotes: HashMap::from([
                (
                    "fork".to_string(),
                    "https://other.example/fork-user/repo.git".to_string(),
                ),
                (
                    "origin".to_string(),
                    "git@codeberg.org:group/repo.git".to_string(),
                ),
            ]),
        };
        let options = ContextOptions {
            remote: Some("fork"),
            ..Default::default()
        };
        let context = resolve_repo_context(&options, &provider, Path::new(".")).unwrap();

        assert_eq!(context.host, "https://other.example");
        assert_eq!(context.full_name(), "fork-user/repo");
    }

    #[test]
    fn uses_explicit_host_and_repo() {
        let provider = MockRemoteProvider::default();
        let options = ContextOptions {
            repo: Some("group/subgroup/repo"),
            host: Some("http://localhost:3000"),
            ..Default::default()
        };
        let context = resolve_repo_context(&options, &provider, Path::new(".")).unwrap();

        assert_eq!(context.host, "http://localhost:3000");
        assert_eq!(context.full_name(), "group/subgroup/repo");
    }

    #[test]
    fn uses_remote_matching_explicit_repo() {
        let provider = MockRemoteProvider {
            remotes: HashMap::from([
                (
                    "fork".to_string(),
                    "https://other.example/fork-user/repo.git".to_string(),
                ),
                (
                    "origin".to_string(),
                    "git@codeberg.org:group/repo.git".to_string(),
                ),
            ]),
        };
        let options = ContextOptions {
            repo: Some("fork-user/repo"),
            ..Default::default()
        };
        let context = resolve_repo_context(&options, &provider, Path::new(".")).unwrap();

        assert_eq!(context.host, "https://other.example");
        assert_eq!(context.full_name(), "fork-user/repo");
    }

    #[test]
    fn uses_active_host_when_no_remote_matches_repo() {
        let provider = MockRemoteProvider::default();
        let options = ContextOptions {
            repo: Some("group/repo"),
            active_host: Some("https://codeberg.org"),
            ..Default::default()
        };
        let context = resolve_repo_context(&options, &provider, Path::new(".")).unwrap();

        assert_eq!(context.host, "https://codeberg.org");
        assert_eq!(context.full_name(), "group/repo");
    }

    #[test]
    fn uses_matching_remote_when_active_host_is_set() {
        let provider = MockRemoteProvider {
            remotes: HashMap::from([
                (
                    "fork".to_string(),
                    "https://other.example/fork-user/repo.git".to_string(),
                ),
                (
                    "origin".to_string(),
                    "git@codeberg.org:group/repo.git".to_string(),
                ),
            ]),
        };
        let options = ContextOptions {
            active_host: Some("https://other.example"),
            ..Default::default()
        };
        let context = resolve_repo_context(&options, &provider, Path::new(".")).unwrap();

        assert_eq!(context.host, "https://other.example");
        assert_eq!(context.full_name(), "fork-user/repo");
    }

    #[test]
    fn reports_missing_context() {
        let provider = MockRemoteProvider::default();
        let error = resolve_repo_context(&ContextOptions::default(), &provider, Path::new("."))
            .unwrap_err();
        assert!(matches!(error, ContextError::MissingContext));
    }

    #[test]
    fn reports_unknown_selected_remote() {
        let provider = MockRemoteProvider::default();
        let options = ContextOptions {
            remote: Some("missing"),
            ..Default::default()
        };
        let error = resolve_repo_context(&options, &provider, Path::new(".")).unwrap_err();
        assert!(matches!(error, ContextError::UnknownRemote(_)));
    }
}
