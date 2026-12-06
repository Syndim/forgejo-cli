use std::io::{IsTerminal, Read};

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};
use forgejo::auth::{AuthStore, normalize_host};

#[derive(Parser)]
#[command(
    name = "forgejo",
    version = forgejo::VERSION,
    about = "Command-line client for Forgejo",
    long_about = None
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Authenticate and manage stored Forgejo credentials.
    Auth(AuthCommand),
    /// Manage Forgejo repositories.
    Repo(RepoCommand),
}

#[derive(Args)]
struct AuthCommand {
    #[command(subcommand)]
    command: AuthSubcommand,
}

#[derive(Subcommand)]
enum AuthSubcommand {
    /// Store a token for a Forgejo host.
    Login {
        /// Forgejo base URL, for example `https://codeberg.org`.
        #[arg(long)]
        host: Option<String>,
        /// Forgejo access token. Omit to enter the token interactively.
        #[arg(long)]
        token: Option<String>,
    },
    /// Show configured hosts and authentication status.
    Status {
        /// Show status for a single host instead of all configured hosts.
        #[arg(long)]
        host: Option<String>,
    },
    /// Remove the stored token for a Forgejo host.
    Logout {
        /// Forgejo base URL. Defaults to the active host.
        #[arg(long)]
        host: Option<String>,
    },
}

fn environment_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn read_token(args_token: Option<&str>) -> anyhow::Result<String> {
    if let Some(token) = args_token.filter(|token| !token.trim().is_empty()) {
        return Ok(token.trim().to_string());
    }

    if let Some(token) = environment_value("FORGEJO_TOKEN") {
        return Ok(token);
    }

    let token = if std::io::stdin().is_terminal() {
        rpassword::prompt_password("Forgejo token: ")?
    } else {
        let mut token = String::new();
        std::io::stdin()
            .read_to_string(&mut token)
            .context("failed to read token from stdin")?;
        token
    };

    let token = token.trim();
    if token.is_empty() {
        bail!("a Forgejo token is required");
    }

    Ok(token.to_string())
}

fn login(host: Option<String>, token: Option<String>) -> anyhow::Result<()> {
    let mut store = AuthStore::load_default()?;
    let host = host
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| environment_value("FORGEJO_HOST"))
        .or_else(|| store.active_host().map(str::to_string))
        .context("no Forgejo host was provided and no active host is configured")?;

    let token = read_token(token.as_deref())?;
    let host = store.set_host(&host, &token)?;
    store.save()?;
    println!("Authenticated with {host}");
    Ok(())
}

fn status(host: Option<String>) -> anyhow::Result<()> {
    let store = AuthStore::load_default()?;
    let config = store.config();

    if let Some(host) = host
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        let host = normalize_host(&host)?;
        let host_auth = config
            .hosts
            .get(&host)
            .context("no authentication is configured for this host")?;
        println!("Host: {host}");
        println!(
            "Token: {}",
            if host_auth.token.trim().is_empty() {
                "missing"
            } else {
                "present"
            }
        );
        return Ok(());
    }

    match store.active_host() {
        Some(host) => println!("Active host: {host}"),
        None => println!("Active host: none"),
    }

    if config.hosts.is_empty() {
        println!("No Forgejo hosts are configured.");
        return Ok(());
    }

    println!("Configured hosts:");
    for (host, host_auth) in &config.hosts {
        let active = if Some(host.as_str()) == store.active_host() {
            " [active]"
        } else {
            ""
        };
        let token = if host_auth.token.trim().is_empty() {
            "token missing"
        } else {
            "token present"
        };
        println!("  {host}{active} {token}");
    }

    Ok(())
}

fn logout(host: Option<String>) -> anyhow::Result<()> {
    let mut store = AuthStore::load_default()?;
    let host = host
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| store.active_host().map(str::to_string))
        .context("no Forgejo host was provided and no active host is configured")?;
    let host = normalize_host(&host)?;

    if !store.config().hosts.contains_key(&host) {
        bail!("no authentication is configured for {host}");
    }

    store.remove_host(&host)?;
    store.save()?;
    println!("Logged out of {host}");
    Ok(())
}

use std::path::Path;
use std::process::Command as ProcessCommand;

use forgejo::api::{CreateForkOption, CreateRepoOption, EditRepoOption, ForgejoClient, Repository};
use forgejo::context::{
    ContextOptions, GitRemoteProvider, RepositoryContext, resolve_repo_context,
};

#[derive(Subcommand)]
enum RepoSubcommand {
    /// Show a repository.
    View {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Open the repository in a browser.
        #[arg(long)]
        web: bool,
        /// Print repository data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List repositories for an owner.
    List {
        /// Repository owner. Defaults to the current checkout owner.
        #[arg(long)]
        owner: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Open the owner page in a browser.
        #[arg(long)]
        web: bool,
        /// Print repository data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(long, default_value = "30")]
        limit: u32,
    },
    /// Create a repository.
    Create {
        /// New repository name.
        name: String,
        /// Owner for the new repository. Defaults to the authenticated user.
        #[arg(long)]
        owner: Option<String>,
        /// Repository visibility.
        #[arg(long, value_enum, default_value = "private")]
        visibility: RepoVisibility,
        /// Repository description.
        #[arg(long)]
        description: Option<String>,
        /// Default branch used when the repository is initialized.
        #[arg(long)]
        default_branch: Option<String>,
        /// Initialize the repository with a README.
        #[arg(long)]
        auto_init: bool,
        /// Print repository data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Fork a repository.
    Fork {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// New fork name.
        #[arg(long)]
        name: Option<String>,
        /// Organization to receive the fork.
        #[arg(long)]
        organization: Option<String>,
        /// Print repository data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Clone a repository.
    Clone {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Destination directory. Defaults to the repository name.
        directory: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Clone using the repository SSH URL.
        #[arg(long)]
        ssh: bool,
        /// Create a shallow clone with the given depth.
        #[arg(long)]
        depth: Option<u32>,
    },
    /// Archive a repository.
    Archive {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print repository data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Unarchive a repository.
    Unarchive {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print repository data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Delete a repository.
    Delete {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Args)]
struct RepoCommand {
    #[command(subcommand)]
    command: RepoSubcommand,
}

#[derive(clap::ValueEnum, Clone, Copy)]
enum RepoVisibility {
    Private,
    Public,
}

fn resolve_context(
    repository: Option<&str>,
    host: Option<&str>,
    remote: Option<&str>,
) -> anyhow::Result<RepositoryContext> {
    let store = AuthStore::load_default()?;
    let env_host = environment_value("FORGEJO_HOST");
    let options = ContextOptions {
        repo: repository,
        host,
        remote,
        env_host: env_host.as_deref(),
        active_host: store.active_host(),
    };

    Ok(resolve_repo_context(
        &options,
        &GitRemoteProvider,
        Path::new("."),
    )?)
}

fn resolve_client(
    repository: Option<&str>,
    host: Option<&str>,
    remote: Option<&str>,
) -> anyhow::Result<(ForgejoClient, Option<RepositoryContext>)> {
    let store = AuthStore::load_default()?;
    let env_host = environment_value("FORGEJO_HOST");
    let options = ContextOptions {
        repo: repository,
        host,
        remote,
        env_host: env_host.as_deref(),
        active_host: store.active_host(),
    };

    let context = match resolve_repo_context(&options, &GitRemoteProvider, Path::new(".")) {
        Ok(context) => Some(context),
        Err(forgejo::context::ContextError::MissingContext) => None,
        Err(error) => return Err(error.into()),
    };

    let host = context
        .as_ref()
        .map(|context| context.host.as_str())
        .or(host)
        .or(env_host.as_deref())
        .or(store.active_host());
    let auth = forgejo::auth::resolve_auth(
        store.config(),
        host,
        None,
        env_host.as_deref(),
        environment_value("FORGEJO_TOKEN").as_deref(),
    )?;
    let client = ForgejoClient::new(auth)?;

    Ok((client, context))
}

fn open_url(url: &str) -> anyhow::Result<()> {
    let status = match std::env::consts::OS {
        "macos" => ProcessCommand::new("open").arg(url).status(),
        "windows" => ProcessCommand::new("cmd")
            .args(["/c", "start", "", url])
            .status(),
        _ => ProcessCommand::new("xdg-open").arg(url).status(),
    };

    status
        .context("failed to launch the browser")?
        .success()
        .then_some(())
        .context("the browser command failed")?;
    Ok(())
}

fn render_repository(repo: &Repository) -> String {
    [
        format!("Repository: {}", repo.full_name),
        format!(
            "Description: {}",
            repo.description.as_deref().unwrap_or("-")
        ),
        format!("Private: {}", repo.private.unwrap_or(false)),
        format!("Archived: {}", repo.archived.unwrap_or(false)),
        format!(
            "Default branch: {}",
            repo.default_branch.as_deref().unwrap_or("-")
        ),
        format!("URL: {}", repo.html_url),
    ]
    .join("\n")
}

fn render_repository_list(repos: &[Repository]) -> String {
    if repos.is_empty() {
        return "No repositories found.".to_string();
    }

    repos
        .iter()
        .map(|repo| repo.full_name.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn confirm(message: &str) -> anyhow::Result<bool> {
    print!("{message} ");
    use std::io::Write;
    std::io::stdout().flush()?;

    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .context("failed to read confirmation")?;
    Ok(answer.trim().eq_ignore_ascii_case("y") || answer.trim().eq_ignore_ascii_case("yes"))
}

fn repo_view(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    web: bool,
    json: bool,
) -> anyhow::Result<()> {
    let (client, _) = resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context = resolve_context(None, host.as_deref(), remote.as_deref())?;
            (context.owner, context.repo)
        }
    };

    let repository = client.get_repository(&owner, &repo)?;
    if web {
        open_url(&repository.html_url)?;
        return Ok(());
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&repository)?);
    } else {
        println!("{}", render_repository(&repository));
    }

    Ok(())
}

fn repo_list(
    owner: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    web: bool,
    json: bool,
    page: u32,
    limit: u32,
) -> anyhow::Result<()> {
    let (client, context) = resolve_client(None, host.as_deref(), remote.as_deref())?;
    let owner = owner.or_else(|| context.as_ref().map(|context| context.owner.clone()));

    let owner = match owner {
        Some(owner) => owner,
        None => client
            .get_json::<forgejo::api::User>("/user")?
            .login
            .context("the authenticated user did not report a login name")?,
    };

    if web {
        let url = format!("{}/{owner}", client.base_url().trim_end_matches('/'));
        open_url(&url)?;
        return Ok(());
    }

    let repositories = client.list_repositories(Some(&owner), page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&repositories)?);
    } else {
        println!("{}", render_repository_list(&repositories));
    }

    Ok(())
}

fn repo_create(
    name: String,
    owner: Option<String>,
    visibility: RepoVisibility,
    description: Option<String>,
    default_branch: Option<String>,
    auto_init: bool,
    json: bool,
) -> anyhow::Result<()> {
    let store = AuthStore::load_default()?;
    let env_host = environment_value("FORGEJO_HOST");
    let auth = forgejo::auth::resolve_auth(
        store.config(),
        None,
        None,
        env_host.as_deref(),
        environment_value("FORGEJO_TOKEN").as_deref(),
    )?;
    let client = ForgejoClient::new(auth)?;
    let owner = match owner {
        Some(owner) => owner,
        None => client
            .get_json::<forgejo::api::User>("/user")?
            .login
            .context("the authenticated user did not report a login name")?,
    };

    let mut payload = CreateRepoOption::new(name);
    payload.description = description;
    payload.private = Some(matches!(visibility, RepoVisibility::Private));
    payload.default_branch = default_branch;
    payload.auto_init = Some(auto_init);

    let current_user = client.get_json::<forgejo::api::User>("/user")?;
    let owner_for_api = if current_user
        .login
        .as_deref()
        .is_some_and(|login| login == owner.as_str())
    {
        None
    } else {
        Some(owner.as_str())
    };
    let repository = client.create_repository(owner_for_api, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&repository)?);
    } else {
        println!("Created {}", repository.full_name);
    }

    Ok(())
}

fn repo_fork(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    name: Option<String>,
    organization: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let (client, context) =
        resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context = context.context("no repository context was found")?;
            (context.owner, context.repo)
        }
    };

    let payload = name.is_some() || organization.is_some();
    let payload = payload.then_some(CreateForkOption { name, organization });
    let fork = client.fork_repository(&owner, &repo, payload.as_ref())?;
    if json {
        println!("{}", serde_json::to_string_pretty(&fork)?);
    } else {
        println!("Forked {}", fork.full_name);
    }

    Ok(())
}

fn repo_clone(
    repository: Option<String>,
    directory: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    ssh: bool,
    depth: Option<u32>,
) -> anyhow::Result<()> {
    let (client, context) =
        resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context = context.context("no repository context was found")?;
            (context.owner, context.repo)
        }
    };

    let repository = client.get_repository(&owner, &repo)?;
    let url = if ssh {
        repository
            .ssh_url
            .context("the repository did not report an SSH clone URL")?
    } else {
        repository
            .clone_url
            .context("the repository did not report an HTTPS clone URL")?
    };
    let destination = directory.unwrap_or_else(|| repo.clone());

    let mut command = ProcessCommand::new("git");
    command.arg("clone").arg(&url);
    if let Some(depth) = depth {
        command.arg("--depth").arg(depth.to_string());
    }
    command.arg(&destination);

    let status = command.status().context("failed to start git clone")?;
    if !status.success() {
        bail!("git clone exited with {status}");
    }

    Ok(())
}

fn repo_set_archived(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    archived: bool,
    json: bool,
) -> anyhow::Result<()> {
    let (client, context) =
        resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context = context.context("no repository context was found")?;
            (context.owner, context.repo)
        }
    };

    let payload = EditRepoOption {
        archived: Some(archived),
    };
    let updated = client.edit_repository(&owner, &repo, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&updated)?);
    } else if archived {
        println!("Archived {}", updated.full_name);
    } else {
        println!("Unarchived {}", updated.full_name);
    }

    Ok(())
}

fn repo_delete(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    yes: bool,
) -> anyhow::Result<()> {
    let (client, context) =
        resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context = context.context("no repository context was found")?;
            (context.owner, context.repo)
        }
    };

    if !yes && !confirm(&format!("Delete {owner}/{repo}? Type yes to confirm:"))? {
        bail!("repository deletion was not confirmed");
    }

    client.delete_repository(&owner, &repo)?;
    println!("Deleted {owner}/{repo}");
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::Auth(auth) => match auth.command {
            AuthSubcommand::Login { host, token } => login(host, token),
            AuthSubcommand::Status { host } => status(host),
            AuthSubcommand::Logout { host } => logout(host),
        },
        Command::Repo(repo) => match repo.command {
            RepoSubcommand::View {
                repository,
                remote,
                host,
                web,
                json,
            } => repo_view(repository, remote, host, web, json),
            RepoSubcommand::List {
                owner,
                remote,
                host,
                web,
                json,
                page,
                limit,
            } => repo_list(owner, remote, host, web, json, page, limit),
            RepoSubcommand::Create {
                name,
                owner,
                visibility,
                description,
                default_branch,
                auto_init,
                json,
            } => repo_create(
                name,
                owner,
                visibility,
                description,
                default_branch,
                auto_init,
                json,
            ),
            RepoSubcommand::Fork {
                repository,
                remote,
                host,
                name,
                organization,
                json,
            } => repo_fork(repository, remote, host, name, organization, json),
            RepoSubcommand::Clone {
                repository,
                directory,
                remote,
                host,
                ssh,
                depth,
            } => repo_clone(repository, directory, remote, host, ssh, depth),
            RepoSubcommand::Archive {
                repository,
                remote,
                host,
                json,
            } => repo_set_archived(repository, remote, host, true, json),
            RepoSubcommand::Unarchive {
                repository,
                remote,
                host,
                json,
            } => repo_set_archived(repository, remote, host, false, json),
            RepoSubcommand::Delete {
                repository,
                remote,
                host,
                yes,
            } => repo_delete(repository, remote, host, yes),
        },
    }
}

#[cfg(test)]
mod tests {
    use forgejo::api::{Repository, User};

    use super::*;

    fn repository() -> Repository {
        Repository {
            id: 1,
            owner: User {
                id: 1,
                login: Some("owner".to_string()),
                full_name: Some("Owner".to_string()),
                avatar_url: None,
                html_url: None,
            },
            name: "repo".to_string(),
            full_name: "owner/repo".to_string(),
            private: Some(true),
            fork: Some(false),
            archived: Some(false),
            description: Some("Test repository".to_string()),
            default_branch: Some("main".to_string()),
            html_url: "https://codeberg.org/owner/repo".to_string(),
            clone_url: Some("https://codeberg.org/owner/repo.git".to_string()),
            ssh_url: Some("git@codeberg.org:owner/repo.git".to_string()),
        }
    }

    #[test]
    fn renders_repository() {
        let rendered = render_repository(&repository());
        assert!(rendered.contains("Repository: owner/repo"));
        assert!(rendered.contains("Private: true"));
        assert!(rendered.contains("Archived: false"));
        assert!(rendered.contains("Default branch: main"));
        assert!(rendered.contains("URL: https://codeberg.org/owner/repo"));
    }

    #[test]
    fn renders_repository_list() {
        let rendered = render_repository_list(&[repository()]);
        assert_eq!(rendered, "owner/repo");
        assert_eq!(render_repository_list(&[]), "No repositories found.");
    }
}
