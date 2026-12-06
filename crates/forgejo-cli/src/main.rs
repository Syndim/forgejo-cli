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
    /// Manage Forgejo issues.
    Issue(IssueCommand),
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

use forgejo::api::{
    Comment, CreateForkOption, CreateIssueCommentOption, CreateIssueOption, CreateRepoOption,
    EditIssueOption, EditRepoOption, ForgejoClient, Issue, IssueFilters, Repository,
    SetIssueLabelsOption,
};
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

#[derive(Subcommand)]
enum IssueSubcommand {
    /// List issues in a repository.
    List {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Issue state.
        #[arg(long, default_value = "open")]
        state: String,
        /// Filter by one or more label names, repeated for each label.
        #[arg(long = "label")]
        labels: Vec<String>,
        /// Search text.
        #[arg(long)]
        search: Option<String>,
        /// Filter by issue or pull request type.
        #[arg(long, default_value = "issues")]
        kind: String,
        /// Filter by one or more milestones, repeated for each milestone.
        #[arg(long = "milestone")]
        milestones: Vec<String>,
        /// Only include issues updated at or after this RFC 3339 timestamp.
        #[arg(long)]
        since: Option<String>,
        /// Only include issues updated before this RFC 3339 timestamp.
        #[arg(long)]
        before: Option<String>,
        /// Filter by issue author.
        #[arg(long)]
        author: Option<String>,
        /// Filter by assignee.
        #[arg(long)]
        assignee: Option<String>,
        /// Filter by users mentioned in the issue.
        #[arg(long)]
        mentioned: Option<String>,
        /// Open the issue list in a browser.
        #[arg(long)]
        web: bool,
        /// Print issue data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(long, default_value = "30")]
        limit: u32,
    },
    /// Show one issue.
    View {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Issue number.
        number: i64,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Open the issue in a browser.
        #[arg(long)]
        web: bool,
        /// Print issue data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Create an issue.
    Create {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Issue title.
        title: String,
        /// Issue body.
        #[arg(long)]
        body: Option<String>,
        /// Read the issue body from a file, or `-` for stdin.
        #[arg(long)]
        body_file: Option<String>,
        /// Assignees, repeated for each user.
        #[arg(long = "assignee")]
        assignees: Vec<String>,
        /// Labels, repeated for each label.
        #[arg(long = "label")]
        labels: Vec<String>,
        /// Milestone ID.
        #[arg(long)]
        milestone: Option<i64>,
        /// Create the issue already closed.
        #[arg(long)]
        closed: bool,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print issue data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Comment on an issue.
    Comment {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Issue number.
        number: i64,
        /// Comment body.
        body: Option<String>,
        /// Read the comment body from a file, or `-` for stdin.
        #[arg(long)]
        body_file: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print comment data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Close an issue.
    Close {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Issue number.
        number: i64,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print issue data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Reopen an issue.
    Reopen {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Issue number.
        number: i64,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print issue data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Edit issue metadata.
    Edit {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Issue number.
        number: i64,
        /// New issue title.
        #[arg(long)]
        title: Option<String>,
        /// New issue body.
        #[arg(long)]
        body: Option<String>,
        /// Read the issue body from a file, or `-` for stdin.
        #[arg(long)]
        body_file: Option<String>,
        /// New issue state.
        #[arg(long)]
        state: Option<String>,
        /// Assignees, repeated for each user.
        #[arg(long = "assignee")]
        assignees: Vec<String>,
        /// Milestone ID.
        #[arg(long)]
        milestone: Option<i64>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print issue data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Assign users to an issue.
    Assign {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Issue number.
        number: i64,
        /// Assignees, repeated for each user.
        #[arg(long = "assignee", required = true)]
        assignees: Vec<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print issue data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Replace the labels on an issue.
    Label {
        /// Repository as `owner/name`. Defaults to the current checkout.
        repository: Option<String>,
        /// Issue number.
        number: i64,
        /// Labels, repeated for each label.
        #[arg(long = "label")]
        labels: Vec<String>,
        /// Remove all labels.
        #[arg(long)]
        clear: bool,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print issue data as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args)]
struct IssueCommand {
    #[command(subcommand)]
    command: IssueSubcommand,
}

fn read_text(
    body: Option<String>,
    body_file: Option<String>,
    what: &str,
) -> anyhow::Result<String> {
    if body.is_some() && body_file.is_some() {
        bail!("only one of --body and --body-file may be used");
    }

    if let Some(body_file) = body_file {
        if body_file == "-" {
            let mut value = String::new();
            std::io::stdin()
                .read_to_string(&mut value)
                .context("failed to read text from stdin")?;
            return Ok(value);
        }

        return std::fs::read_to_string(body_file).context("failed to read body file");
    }

    if let Some(body) = body {
        return Ok(body);
    }

    if !std::io::stdin().is_terminal() {
        let mut value = String::new();
        std::io::stdin()
            .read_to_string(&mut value)
            .context("failed to read text from stdin")?;
        return Ok(value);
    }

    bail!("a {what} is required; use --body, --body-file, or pipe text to stdin");
}

fn resolve_label_ids(
    labels: &[String],
    client: &ForgejoClient,
    owner: &str,
    repo: &str,
) -> anyhow::Result<Vec<i64>> {
    if labels.is_empty() {
        return Ok(Vec::new());
    }

    let repository_labels = client.list_repository_labels(owner, repo, 1, 100)?;
    let mut ids = Vec::new();
    for label in labels {
        if let Ok(id) = label.parse::<i64>() {
            ids.push(id);
            continue;
        }

        let found = repository_labels
            .iter()
            .find(|repository_label| repository_label.name.eq_ignore_ascii_case(label))
            .with_context(|| format!("label {label} was not found"))?;
        ids.push(found.id);
    }

    Ok(ids)
}

fn render_issue(issue: &Issue) -> String {
    let labels = issue
        .labels
        .as_ref()
        .map(|labels| {
            labels
                .iter()
                .map(|label| label.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let assignees = issue
        .assignees
        .as_ref()
        .map(|assignees| {
            assignees
                .iter()
                .filter_map(|assignee| assignee.login.as_deref())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();

    [
        format!(
            "#{number} {title} [{state}]",
            number = issue.number,
            title = issue.title,
            state = issue.state
        ),
        format!(
            "Author: {}",
            issue
                .user
                .as_ref()
                .and_then(|user| user.login.as_deref())
                .unwrap_or("-")
        ),
        format!("Assignees: {assignees}"),
        format!("Labels: {labels}"),
        format!(
            "Milestone: {}",
            issue
                .milestone
                .as_ref()
                .map(|milestone| milestone.title.as_str())
                .unwrap_or("-")
        ),
        format!("Created: {}", issue.created_at),
        format!("Updated: {}", issue.updated_at),
        format!("URL: {}", issue.html_url),
        issue.body.as_deref().unwrap_or("").to_string(),
    ]
    .join("\n")
}

fn render_issue_list(issues: &[Issue]) -> String {
    if issues.is_empty() {
        return "No issues found.".to_string();
    }

    issues
        .iter()
        .map(|issue| {
            format!(
                "#{number} {title} [{state}]",
                number = issue.number,
                title = issue.title,
                state = issue.state
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_comment(comment: &Comment) -> String {
    [
        format!("Comment: {}", comment.id),
        format!(
            "Author: {}",
            comment
                .user
                .as_ref()
                .and_then(|user| user.login.as_deref())
                .unwrap_or("-")
        ),
        format!("URL: {}", comment.html_url.as_deref().unwrap_or("-")),
        comment.body.clone(),
    ]
    .join("\n")
}

#[allow(clippy::too_many_arguments)]
fn issue_filters(
    state: String,
    labels: Vec<String>,
    search: Option<String>,
    kind: String,
    milestones: Vec<String>,
    since: Option<String>,
    before: Option<String>,
    author: Option<String>,
    assignee: Option<String>,
    mentioned: Option<String>,
) -> IssueFilters {
    IssueFilters {
        state: Some(state),
        labels,
        search,
        issue_type: Some(kind),
        milestones,
        since,
        before,
        created_by: author,
        assigned_by: assignee,
        mentioned_by: mentioned,
    }
}

#[allow(clippy::too_many_arguments)]
fn issue_list(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    filters: IssueFilters,
    web: bool,
    json: bool,
    page: u32,
    limit: u32,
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

    if web {
        let url = format!(
            "{}/{owner}/{repo}/issues",
            client.base_url().trim_end_matches('/')
        );
        open_url(&url)?;
        return Ok(());
    }

    let issues = client.list_issues(&owner, &repo, &filters, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&issues)?);
    } else {
        println!("{}", render_issue_list(&issues));
    }

    Ok(())
}

fn issue_view(
    repository: Option<String>,
    number: i64,
    remote: Option<String>,
    host: Option<String>,
    web: bool,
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

    let issue = client.get_issue(&owner, &repo, number)?;
    if web {
        open_url(&issue.html_url)?;
        return Ok(());
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&issue)?);
    } else {
        println!("{}", render_issue(&issue));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn issue_create(
    repository: Option<String>,
    title: String,
    body: Option<String>,
    body_file: Option<String>,
    assignees: Vec<String>,
    labels: Vec<String>,
    milestone: Option<i64>,
    closed: bool,
    remote: Option<String>,
    host: Option<String>,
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

    let body = if body.is_some() || body_file.is_some() || !std::io::stdin().is_terminal() {
        Some(read_text(body, body_file, "issue body")?)
    } else {
        None
    };
    let label_ids = resolve_label_ids(&labels, &client, &owner, &repo)?;
    let mut payload = CreateIssueOption::new(title);
    payload.body = body;
    payload.assignees = Some(assignees).filter(|assignees| !assignees.is_empty());
    payload.labels = Some(label_ids).filter(|labels| !labels.is_empty());
    payload.milestone = milestone;
    payload.closed = Some(closed);

    let issue = client.create_issue(&owner, &repo, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&issue)?);
    } else {
        println!("Created #{number}", number = issue.number);
    }

    Ok(())
}

fn issue_comment(
    repository: Option<String>,
    number: i64,
    body: Option<String>,
    body_file: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    let body = read_text(body, body_file, "comment body")?;
    let payload = CreateIssueCommentOption { body };
    let comment = client.create_issue_comment(&owner, &repo, number, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&comment)?);
    } else {
        println!("{}", render_comment(&comment));
    }

    Ok(())
}

fn issue_set_state(
    repository: Option<String>,
    number: i64,
    state: &str,
    remote: Option<String>,
    host: Option<String>,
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

    let payload = EditIssueOption {
        state: Some(state.to_string()),
        ..Default::default()
    };
    let issue = client.edit_issue(&owner, &repo, number, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&issue)?);
    } else {
        println!(
            "#{number} {state}",
            number = issue.number,
            state = issue.state
        );
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn issue_edit(
    repository: Option<String>,
    number: i64,
    title: Option<String>,
    body: Option<String>,
    body_file: Option<String>,
    state: Option<String>,
    assignees: Vec<String>,
    milestone: Option<i64>,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let body = if body.is_some() || body_file.is_some() {
        Some(read_text(body, body_file, "issue body")?)
    } else {
        None
    };

    if title.is_none()
        && body.is_none()
        && state.is_none()
        && assignees.is_empty()
        && milestone.is_none()
    {
        bail!("at least one issue field must be changed");
    }

    let payload = EditIssueOption {
        title,
        body,
        state,
        assignees: Some(assignees).filter(|assignees| !assignees.is_empty()),
        milestone,
    };
    let (client, context) =
        resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context = context.context("no repository context was found")?;
            (context.owner, context.repo)
        }
    };

    let issue = client.edit_issue(&owner, &repo, number, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&issue)?);
    } else {
        println!("{}", render_issue(&issue));
    }

    Ok(())
}

fn issue_assign(
    repository: Option<String>,
    number: i64,
    assignees: Vec<String>,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let payload = EditIssueOption {
        assignees: Some(assignees),
        ..Default::default()
    };
    let (client, context) =
        resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context = context.context("no repository context was found")?;
            (context.owner, context.repo)
        }
    };

    let issue = client.edit_issue(&owner, &repo, number, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&issue)?);
    } else {
        println!("Updated assignees on #{}", issue.number);
    }

    Ok(())
}

fn issue_label(
    repository: Option<String>,
    number: i64,
    labels: Vec<String>,
    clear: bool,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    if !clear && labels.is_empty() {
        bail!("provide at least one --label or use --clear");
    }

    let (client, context) =
        resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context = context.context("no repository context was found")?;
            (context.owner, context.repo)
        }
    };

    let ids = if clear {
        Vec::new()
    } else {
        resolve_label_ids(&labels, &client, &owner, &repo)?
    };
    let payload = SetIssueLabelsOption { labels: ids };
    let issue = client.set_issue_labels(&owner, &repo, number, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&issue)?);
    } else {
        println!("Updated labels on #{}", issue.number);
    }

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
        Command::Issue(issue) => match issue.command {
            IssueSubcommand::List {
                repository,
                remote,
                host,
                state,
                labels,
                search,
                kind,
                milestones,
                since,
                before,
                author,
                assignee,
                mentioned,
                web,
                json,
                page,
                limit,
            } => issue_list(
                repository,
                remote,
                host,
                issue_filters(
                    state, labels, search, kind, milestones, since, before, author, assignee,
                    mentioned,
                ),
                web,
                json,
                page,
                limit,
            ),
            IssueSubcommand::View {
                repository,
                number,
                remote,
                host,
                web,
                json,
            } => issue_view(repository, number, remote, host, web, json),
            IssueSubcommand::Create {
                repository,
                title,
                body,
                body_file,
                assignees,
                labels,
                milestone,
                closed,
                remote,
                host,
                json,
            } => issue_create(
                repository, title, body, body_file, assignees, labels, milestone, closed, remote,
                host, json,
            ),
            IssueSubcommand::Comment {
                repository,
                number,
                body,
                body_file,
                remote,
                host,
                json,
            } => issue_comment(repository, number, body, body_file, remote, host, json),
            IssueSubcommand::Close {
                repository,
                number,
                remote,
                host,
                json,
            } => issue_set_state(repository, number, "closed", remote, host, json),
            IssueSubcommand::Reopen {
                repository,
                number,
                remote,
                host,
                json,
            } => issue_set_state(repository, number, "open", remote, host, json),
            IssueSubcommand::Edit {
                repository,
                number,
                title,
                body,
                body_file,
                state,
                assignees,
                milestone,
                remote,
                host,
                json,
            } => issue_edit(
                repository, number, title, body, body_file, state, assignees, milestone, remote,
                host, json,
            ),
            IssueSubcommand::Assign {
                repository,
                number,
                assignees,
                remote,
                host,
                json,
            } => issue_assign(repository, number, assignees, remote, host, json),
            IssueSubcommand::Label {
                repository,
                number,
                labels,
                clear,
                remote,
                host,
                json,
            } => issue_label(repository, number, labels, clear, remote, host, json),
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

    fn issue() -> Issue {
        Issue {
            id: 1,
            number: 1,
            title: "Test issue".to_string(),
            state: "open".to_string(),
            body: Some("Issue body".to_string()),
            user: Some(User {
                id: 1,
                login: Some("octocat".to_string()),
                full_name: None,
                avatar_url: None,
                html_url: None,
            }),
            assignees: Some(vec![User {
                id: 2,
                login: Some("assignee".to_string()),
                full_name: None,
                avatar_url: None,
                html_url: None,
            }]),
            labels: Some(vec![forgejo::api::Label {
                id: 1,
                name: "bug".to_string(),
                color: "#ff0000".to_string(),
                description: None,
            }]),
            milestone: Some(forgejo::api::Milestone {
                id: 1,
                title: "v1.0".to_string(),
                description: None,
                due_on: None,
            }),
            html_url: "https://codeberg.org/owner/repo/issues/1".to_string(),
            url: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-02T00:00:00Z".to_string(),
            closed_at: None,
            due_date: None,
            is_locked: Some(false),
            pin_order: None,
            pull_request: None,
            repository: None,
        }
    }

    fn comment() -> Comment {
        Comment {
            id: 1,
            body: "Test comment".to_string(),
            user: Some(User {
                id: 1,
                login: Some("octocat".to_string()),
                full_name: None,
                avatar_url: None,
                html_url: None,
            }),
            html_url: Some("https://codeberg.org/owner/repo/issues/1#issuecomment-1".to_string()),
            issue_url: None,
            pull_request_url: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn renders_issue() {
        let rendered = render_issue(&issue());
        assert!(rendered.contains("#1 Test issue [open]"));
        assert!(rendered.contains("Author: octocat"));
        assert!(rendered.contains("Assignees: assignee"));
        assert!(rendered.contains("Labels: bug"));
        assert!(rendered.contains("Milestone: v1.0"));
        assert!(rendered.contains("Issue body"));
    }

    #[test]
    fn renders_issue_list_and_comment() {
        assert_eq!(render_issue_list(&[issue()]), "#1 Test issue [open]");
        assert_eq!(render_issue_list(&[]), "No issues found.");

        let rendered = render_comment(&comment());
        assert!(rendered.contains("Comment: 1"));
        assert!(rendered.contains("Author: octocat"));
        assert!(rendered.contains("Test comment"));
    }

    #[test]
    fn renders_repository_list() {
        let rendered = render_repository_list(&[repository()]);
        assert_eq!(rendered, "owner/repo");
        assert_eq!(render_repository_list(&[]), "No repositories found.");
    }
}
