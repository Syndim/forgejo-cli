use std::io::{IsTerminal, Read, Write};

use anyhow::{Context, bail};
use clap::{Args, CommandFactory, Parser, Subcommand};
mod domains;

use domains::{
    BranchCommand, CollaboratorCommand, CommentCommand, CommitCommand, ContentCommand,
    MilestoneCommand, PackageCommand, ProjectCommand, PullReviewCommand, ReleaseAssetRenameCommand,
    RunnerCommand, TagCommand, TeamCommand, WebhookCommand,
};
use forgejo::api::{
    ActionArtifact, ActionRun, ActionRunFilters, ActionRunJob, Attachment, Comment, Content,
    CreateForkOption, CreateIssueCommentOption, CreateIssueOption, CreateLabelOption,
    CreatePullRequestOption, CreatePullReviewOption, CreateReleaseOption, CreateRepoOption,
    DispatchWorkflowOption, EditIssueOption, EditLabelOption, EditPullRequestOption,
    EditReleaseOption, EditRepoOption, ForgejoClient, GPGKey, Issue, IssueFilters, JobLogOptions,
    Label, MergePullRequestOption, Method, NotificationFilters, NotificationThread, Organization,
    PublicKey, PullRequest, PullRequestFilters, PullReview, Release, Repository,
    SearchIssueFilters, SearchRepoFilters, SetIssueLabelsOption, User,
};
use forgejo::auth::{AuthStore, normalize_host};
use forgejo::context::{
    ContextOptions, GitRemoteProvider, RepositoryContext, resolve_repo_context,
};

#[derive(Parser)]
#[command(
    name = "fgj",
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
    /// Manage Forgejo pull requests.
    #[command(name = "pr")]
    PullRequest(PullRequestCommand),
    /// Rename a release asset.
    ReleaseAssetRename(ReleaseAssetRenameCommand),
    /// Manage Forgejo releases.
    Release(ReleaseCommand),
    /// Manage Forgejo repository labels.
    Label(LabelCommand),
    /// Manage Forgejo Actions workflows.
    Workflow(WorkflowCommand),
    /// Manage Forgejo Actions runs.
    Run(RunCommand),
    /// Manage Forgejo Actions secrets.
    Secret(SecretCommand),
    /// Manage Forgejo Actions variables.
    Variable(VariableCommand),
    /// Manage Forgejo organizations.
    Org(OrgCommand),
    /// Inspect Forgejo users.
    User(UserCommand),
    /// Manage Forgejo SSH keys.
    #[command(name = "ssh-key")]
    SshKey(SshKeyCommand),
    /// Manage Forgejo GPG keys.
    #[command(name = "gpg-key")]
    GpgKey(GpgKeyCommand),
    /// Call Forgejo API endpoints directly.
    Api(ApiCommand),
    /// Manage Forgejo notifications.
    Notification(NotificationCommand),
    /// Search Forgejo repositories, issues, and pull requests.
    Search(SearchCommand),
    /// Manage Forgejo CLI configuration.
    Config(ConfigCommand),
    /// Manage command aliases.
    Alias(AliasCommand),
    /// Generate shell completion scripts.
    Completion {
        /// Target shell.
        #[arg(short = 's', long = "shell", value_enum)]
        shell: Shell,
    },
    /// Open Forgejo pages in a browser.
    Browse(BrowseCommand),
    /// Show assigned issues, pull requests, and notifications.
    Status {
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print status as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
    /// Manage Forgejo issue and pull request comments.
    Comment(CommentCommand),
    /// Manage pull request reviews.
    PullReview(PullReviewCommand),
    /// Manage Forgejo branches.
    Branch(BranchCommand),
    /// Manage Forgejo tags.
    Tag(TagCommand),
    /// Manage Forgejo commits.
    Commit(CommitCommand),
    /// Manage Forgejo milestones.
    Milestone(MilestoneCommand),
    /// Manage repository collaborators.
    Collaborator(CollaboratorCommand),
    /// Manage organization teams.
    Team(TeamCommand),
    /// Manage Forgejo webhooks.
    Webhook(WebhookCommand),
    /// Write Forgejo repository content.
    Content(ContentCommand),
    /// Manage Forgejo projects.
    Project(ProjectCommand),
    /// Manage Forgejo packages.
    Package(PackageCommand),
    /// Manage Forgejo Actions runners.
    Runner(RunnerCommand),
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
        #[arg(long = "hostname", alias = "host")]
        host: Option<String>,
        /// Forgejo access token. Omit to enter the token interactively.
        #[arg(long)]
        token: Option<String>,
    },
    /// Show configured hosts and authentication status.
    Status {
        /// Show status for a single host instead of all configured hosts.
        #[arg(long = "hostname", alias = "host")]
        host: Option<String>,
    },
    /// Remove the stored token for a Forgejo host.
    Logout {
        /// Forgejo base URL. Defaults to the active host.
        #[arg(long = "hostname", alias = "host")]
        host: Option<String>,
    },
    /// Configure Git credential handling for Forgejo HTTPS remotes.
    SetupGit {
        /// Forgejo base URL. Defaults to the active host.
        #[arg(long = "hostname", alias = "host")]
        host: Option<String>,
    },
    /// Emit a Git credential response.
    Credential {
        /// Forgejo base URL. Defaults to the credential protocol host.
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

use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;

#[derive(Subcommand)]
enum RepoSubcommand {
    /// Show a repository.
    View {
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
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
        #[arg(short = 'L', long, default_value = "30")]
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
        #[arg(short = 'R', long = "repo")]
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
        #[arg(short = 'R', long = "repo")]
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
        #[arg(short = 'R', long = "repo")]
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
        #[arg(short = 'R', long = "repo")]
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
        #[arg(short = 'R', long = "repo")]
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
    /// Edit repository settings.
    Edit {
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Repository description.
        #[arg(short = 'd', long)]
        description: Option<String>,
        /// Repository home page URL.
        #[arg(long = "homepage")]
        homepage: Option<String>,
        /// Default branch.
        #[arg(long)]
        default_branch: Option<String>,
        /// Repository visibility.
        #[arg(long, value_enum)]
        visibility: Option<RepoVisibility>,
        /// Enable or disable issues.
        #[arg(long)]
        enable_issues: Option<bool>,
        /// Enable or disable projects.
        #[arg(long)]
        enable_projects: Option<bool>,
        /// Enable or disable releases.
        #[arg(long)]
        enable_releases: Option<bool>,
        /// Enable or disable wiki.
        #[arg(long)]
        enable_wiki: Option<bool>,
        /// Enable or disable Actions.
        #[arg(long)]
        enable_actions: Option<bool>,
        /// Make the repository a template.
        #[arg(long)]
        template: Option<bool>,
        /// Print repository data as JSON.
        #[arg(long)]
        json: bool,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Rename a repository.
    Rename {
        /// New repository name.
        new_name: String,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Skip the confirmation prompt.
        #[arg(short = 'y', long)]
        yes: bool,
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
    /// Sync a mirror or fork.
    Sync {
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Force a fork sync instead of auto-detecting.
        #[arg(long)]
        fork: bool,
        /// Force a mirror sync instead of auto-detecting.
        #[arg(long)]
        mirror: bool,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Set, view, or unset the default repository.
    SetDefault {
        /// Repository as `owner/name`.
        repository: Option<String>,
        /// View the current default repository.
        #[arg(short = 'v', long)]
        view: bool,
        /// Unset the current default repository.
        #[arg(short = 'u', long)]
        unset: bool,
    },
    /// Read a file from a repository.
    ReadFile {
        /// Repository file path.
        path: String,
        /// Branch, tag, or commit.
        #[arg(long)]
        reference: Option<String>,
        /// Output file.
        #[arg(short = 'o', long)]
        output: Option<String>,
        /// Print content metadata as JSON.
        #[arg(long)]
        json: bool,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Manage deploy keys.
    DeployKey {
        #[command(subcommand)]
        command: DeployKeySubcommand,
    },
    /// List and view gitignore templates.
    Gitignore {
        #[command(subcommand)]
        command: RepoTemplateCommand,
    },
    /// List and view licenses.
    License {
        #[command(subcommand)]
        command: RepoTemplateCommand,
    },
    /// List repository directory contents.
    ReadDir {
        /// Repository path. Defaults to the repository root.
        path: Option<String>,
        /// Branch, tag, or commit.
        #[arg(long)]
        reference: Option<String>,
        /// Print directory metadata as JSON.
        #[arg(long)]
        json: bool,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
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
    let default_repo = forgejo::config::Config::load_default()
        .ok()
        .and_then(|config| config.get_setting("default_repo").map(str::to_string));
    let options = ContextOptions {
        repo: repository.or(default_repo.as_deref()),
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

pub(crate) fn resolve_client(
    repository: Option<&str>,
    host: Option<&str>,
    remote: Option<&str>,
) -> anyhow::Result<(ForgejoClient, Option<RepositoryContext>)> {
    let store = AuthStore::load_default()?;
    let env_host = environment_value("FORGEJO_HOST");
    let default_repo = forgejo::config::Config::load_default()
        .ok()
        .and_then(|config| config.get_setting("default_repo").map(str::to_string));
    let options = ContextOptions {
        repo: repository.or(default_repo.as_deref()),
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

pub(crate) fn confirm(message: &str) -> anyhow::Result<bool> {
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
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;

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
        ..Default::default()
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

#[allow(clippy::too_many_arguments)]
fn repo_edit(
    repository: Option<String>,
    description: Option<String>,
    homepage: Option<String>,
    default_branch: Option<String>,
    visibility: Option<RepoVisibility>,
    enable_issues: Option<bool>,
    enable_projects: Option<bool>,
    enable_releases: Option<bool>,
    enable_wiki: Option<bool>,
    enable_actions: Option<bool>,
    template: Option<bool>,
    json: bool,
    remote: Option<String>,
    host: Option<String>,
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

    let payload = forgejo::api::EditRepoOption {
        description,
        website: homepage,
        default_branch,
        private: visibility.map(|value| matches!(value, RepoVisibility::Private)),
        has_issues: enable_issues,
        has_projects: enable_projects,
        has_releases: enable_releases,
        has_wiki: enable_wiki,
        has_actions: enable_actions,
        template,
        ..Default::default()
    };
    let updated = client.edit_repository(&owner, &repo, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&updated)?);
    } else {
        println!("Updated {}", updated.full_name);
    }

    Ok(())
}

fn repo_rename(
    new_name: String,
    repository: Option<String>,
    yes: bool,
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

    if !yes
        && !confirm(&format!(
            "Rename {owner}/{repo} to {new_name}? Type yes to confirm:"
        ))?
    {
        bail!("repository rename was not confirmed");
    }

    let payload = forgejo::api::EditRepoOption {
        name: Some(new_name.clone()),
        ..Default::default()
    };
    let updated = client.edit_repository(&owner, &repo, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&updated)?);
    } else {
        println!("Renamed to {}", updated.full_name);
    }

    Ok(())
}

fn repo_sync(
    repository: Option<String>,
    fork: bool,
    mirror: bool,
    remote: Option<String>,
    host: Option<String>,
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
    let is_fork = fork || (!mirror && repository.fork.unwrap_or(false));
    if is_fork {
        client.sync_fork_repository(&owner, &repo)?;
    } else {
        client.mirror_sync_repository(&owner, &repo)?;
    }
    println!("Synced {owner}/{repo}");
    Ok(())
}

fn repo_set_default(repository: Option<String>, view: bool, unset: bool) -> anyhow::Result<()> {
    let mut config = forgejo::config::Config::load_default()?;

    if view {
        match config.get_setting("default_repo") {
            Some(value) => println!("{value}"),
            None => println!("No default repository is set."),
        }
        return Ok(());
    }

    if unset {
        config.settings.remove("default_repo");
        config.save()?;
        println!("Unset default repository");
        return Ok(());
    }

    let repository = repository.context("provide a repository as `owner/name`")?;
    forgejo::context::parse_repo_slug(&repository)?;
    config.set_setting("default_repo", &repository);
    config.save()?;
    println!("Set default repository to {repository}");
    Ok(())
}

fn repo_read_file(
    path: String,
    reference: Option<String>,
    output: Option<String>,
    json: bool,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    let content = client.read_file(&owner, &repo, &path, reference.as_deref())?;
    let decoded = match content.content.as_deref() {
        Some(value) if content.encoding.as_deref() == Some("base64") => {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD
                .decode(value.as_bytes())
                .context("failed to decode file content")?
        }
        _ => content.content.as_deref().unwrap_or("").as_bytes().to_vec(),
    };

    match output.map(std::path::PathBuf::from) {
        Some(output) => {
            if let Some(parent) = output
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                std::fs::create_dir_all(parent).context("failed to create output directory")?;
            }
            std::fs::write(&output, decoded).context("failed to write file")?;
            println!("Saved to {}", output.display());
        }
        None => {
            if json {
                println!("{}", serde_json::to_string_pretty(&content)?);
            } else {
                std::io::stdout()
                    .write_all(&decoded)
                    .context("failed to write file to stdout")?;
            }
        }
    }

    Ok(())
}

fn repo_read_dir(
    path: Option<String>,
    reference: Option<String>,
    json: bool,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    let path = path.unwrap_or_default();
    let contents = client.read_directory(&owner, &repo, &path, reference.as_deref())?;
    if json {
        println!("{}", serde_json::to_string_pretty(&contents)?);
    } else if contents.is_empty() {
        println!("No entries found.");
    } else {
        println!(
            "{}",
            contents
                .iter()
                .map(|content| format!("{} {}", content.entry_type, content.path))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    Ok(())
}

#[derive(Subcommand)]
enum RepoTemplateCommand {
    List {
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    View {
        /// Template name.
        name: String,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Subcommand)]
enum DeployKeySubcommand {
    List {
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
    Add {
        /// Key title.
        #[arg(long)]
        title: String,
        /// SSH public key.
        #[arg(long)]
        key: Option<String>,
        /// Read the SSH public key from a file, or `-` for stdin.
        #[arg(long)]
        key_file: Option<String>,
        /// Make the key read-only.
        #[arg(long)]
        read_only: bool,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Delete {
        /// Key ID.
        key_id: i64,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
}

fn render_deploy_key(key: &forgejo::api::DeployKey) -> String {
    [
        format!("Key: {}", key.id),
        format!("Title: {}", key.title),
        format!("Fingerprint: {}", key.fingerprint.as_deref().unwrap_or("-")),
        format!("Read only: {}", key.read_only.unwrap_or(false)),
    ]
    .join("\n")
}

fn deploy_key_list(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    let keys = client.list_deploy_keys(&owner, &repo, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&keys)?);
    } else if keys.is_empty() {
        println!("No deploy keys found.");
    } else {
        println!(
            "{}",
            keys.iter()
                .map(|key| format!("#{} {}", key.id, key.title))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn deploy_key_add(
    title: String,
    key: Option<String>,
    key_file: Option<String>,
    read_only: bool,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let key = read_text(key, key_file, "SSH public key")?;
    let (client, context) =
        resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context = context.context("no repository context was found")?;
            (context.owner, context.repo)
        }
    };

    let payload = forgejo::api::CreateKeyOption {
        title,
        key,
        read_only: Some(read_only),
    };
    let added = client.add_deploy_key(&owner, &repo, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&added)?);
    } else {
        println!("{}", render_deploy_key(&added));
    }

    Ok(())
}

fn deploy_key_delete(
    key_id: i64,
    yes: bool,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    if !yes && !confirm(&format!("Delete deploy key {key_id}? Type yes to confirm:"))? {
        bail!("deploy key deletion was not confirmed");
    }

    client.delete_deploy_key(&owner, &repo, key_id)?;
    println!("Deleted deploy key {key_id}");
    Ok(())
}

fn repo_gitignore(command: RepoTemplateCommand) -> anyhow::Result<()> {
    let host = match &command {
        RepoTemplateCommand::List { host } => host.clone(),
        RepoTemplateCommand::View { host, .. } => host.clone(),
    };
    let client = create_client_without_context(host.as_deref(), None)?;

    match command {
        RepoTemplateCommand::List { .. } => {
            let templates = client.list_gitignore_templates()?;
            println!("{}", templates.join("\n"));
        }
        RepoTemplateCommand::View { name, .. } => {
            let template = client.get_gitignore_template(&name)?;
            println!("Name: {}", template.name);
            println!("{}", template.source);
        }
    }

    Ok(())
}

fn repo_license(command: RepoTemplateCommand) -> anyhow::Result<()> {
    let host = match &command {
        RepoTemplateCommand::List { host } => host.clone(),
        RepoTemplateCommand::View { host, .. } => host.clone(),
    };
    let client = create_client_without_context(host.as_deref(), None)?;

    match command {
        RepoTemplateCommand::List { .. } => {
            let licenses = client.list_license_templates()?;
            for license in licenses {
                println!("{}\t{}", license.key, license.name);
            }
        }
        RepoTemplateCommand::View { name, .. } => {
            let license = client.get_license_template(&name)?;
            println!("Name: {}", license.name);
            println!("Key: {}", license.key);
            println!("URL: {}", license.url.as_deref().unwrap_or("-"));
            println!("{}", license.body);
        }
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
    /// Show assigned and review-requested issues.
    Status {
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List issues in a repository.
    #[command(alias = "ls")]
    List {
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Issue state.
        #[arg(short = 's', long, default_value = "open")]
        state: String,
        /// Filter by one or more label names, repeated for each label.
        #[arg(short = 'l', long = "label")]
        labels: Vec<String>,
        /// Search text.
        #[arg(short = 'S', long)]
        search: Option<String>,
        /// Filter by issue or pull request type.
        #[arg(long = "type", default_value = "issues")]
        kind: String,
        /// Filter by one or more milestones, repeated for each milestone.
        #[arg(short = 'm', long = "milestone")]
        milestones: Vec<String>,
        /// Only include issues updated at or after this RFC 3339 timestamp.
        #[arg(long)]
        since: Option<String>,
        /// Only include issues updated before this RFC 3339 timestamp.
        #[arg(long)]
        before: Option<String>,
        /// Filter by issue author.
        #[arg(short = 'A', long)]
        author: Option<String>,
        /// Filter by assignee.
        #[arg(short = 'a', long)]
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
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
    /// Show one issue.
    View {
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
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
        /// Issue title.
        title: String,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Issue body.
        #[arg(short = 'b', long)]
        body: Option<String>,
        /// Read the issue body from a file, or `-` for stdin.
        #[arg(short = 'F', long)]
        body_file: Option<String>,
        /// Assignees, repeated for each user.
        #[arg(short = 'a', long = "assignee")]
        assignees: Vec<String>,
        /// Labels, repeated for each label.
        #[arg(short = 'l', long = "label")]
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
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Comment body.
        body: Option<String>,
        /// Read the comment body from a file, or `-` for stdin.
        #[arg(short = 'F', long)]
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
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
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
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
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
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// New issue title.
        #[arg(short = 't', long)]
        title: Option<String>,
        /// New issue body.
        #[arg(short = 'b', long)]
        body: Option<String>,
        /// Read the issue body from a file, or `-` for stdin.
        #[arg(short = 'F', long)]
        body_file: Option<String>,
        /// New issue state.
        #[arg(long)]
        state: Option<String>,
        /// Assignees, repeated for each user.
        #[arg(short = 'a', long = "assignee")]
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
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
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
    /// Delete an issue.
    Delete {
        /// Issue or pull request number.
        number: i64,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
    /// Lock an issue.
    Lock {
        /// Issue or pull request number.
        number: i64,
        /// Lock reason.
        #[arg(long)]
        reason: Option<String>,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
    /// Unlock an issue.
    Unlock {
        /// Issue or pull request number.
        number: i64,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
    /// Pin an issue.
    Pin {
        /// Issue or pull request number.
        number: i64,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
    /// Unpin an issue.
    Unpin {
        /// Issue or pull request number.
        number: i64,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
    /// Replace the labels on an issue.
    Label {
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Labels, repeated for each label.
        #[arg(short = 'l', long = "label")]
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

pub(crate) fn read_text(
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

pub(crate) fn render_comment(comment: &Comment) -> String {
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

fn issue_status(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let (client, _) = resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let assigned = client.search_issues(
        &forgejo::api::SearchIssueFilters {
            state: Some("open".to_string()),
            issue_type: Some("issues".to_string()),
            assigned: true,
            ..Default::default()
        },
        1,
        30,
    )?;
    let mentioned = client.search_issues(
        &forgejo::api::SearchIssueFilters {
            state: Some("open".to_string()),
            issue_type: Some("issues".to_string()),
            mentioned: true,
            ..Default::default()
        },
        1,
        30,
    )?;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "assigned": assigned,
                "mentioned": mentioned,
            }))?
        );
        return Ok(());
    }

    println!("Assigned issues:");
    println!("{}", render_issue_list(&assigned));
    println!("Mentioned issues:");
    println!("{}", render_issue_list(&mentioned));
    Ok(())
}

fn pr_status(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let (client, _) = resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let assigned = client.search_issues(
        &forgejo::api::SearchIssueFilters {
            state: Some("open".to_string()),
            issue_type: Some("pulls".to_string()),
            assigned: true,
            ..Default::default()
        },
        1,
        30,
    )?;
    let review_requested = client.search_issues(
        &forgejo::api::SearchIssueFilters {
            state: Some("open".to_string()),
            issue_type: Some("pulls".to_string()),
            review_requested: true,
            ..Default::default()
        },
        1,
        30,
    )?;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "assigned": assigned,
                "reviewRequested": review_requested,
            }))?
        );
        return Ok(());
    }

    println!("Assigned pull requests:");
    println!("{}", render_issue_list(&assigned));
    println!("Review requested:");
    println!("{}", render_issue_list(&review_requested));
    Ok(())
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

fn issue_delete(
    number: i64,
    yes: bool,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    if !yes && !confirm(&format!("Delete issue #{number}? Type yes to confirm:"))? {
        bail!("issue deletion was not confirmed");
    }

    client.delete_issue(&owner, &repo, number)?;
    println!("Deleted issue #{number}");
    Ok(())
}

fn issue_lock(
    number: i64,
    reason: Option<String>,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    client.lock_issue(&owner, &repo, number, reason.as_deref())?;
    println!("Locked #{number}");
    Ok(())
}

fn issue_unlock(
    number: i64,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    client.unlock_issue(&owner, &repo, number)?;
    println!("Unlocked #{number}");
    Ok(())
}

fn issue_pin(
    number: i64,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    client.pin_issue(&owner, &repo, number)?;
    println!("Pinned #{number}");
    Ok(())
}

fn issue_unpin(
    number: i64,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    client.unpin_issue(&owner, &repo, number)?;
    println!("Unpinned #{number}");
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

#[derive(Subcommand)]
enum PullRequestSubcommand {
    /// Show assigned and review-requested pull requests.
    Status {
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List pull requests.
    #[command(alias = "ls")]
    List {
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Pull request state.
        #[arg(short = 's', long, default_value = "open")]
        state: String,
        /// Sort order.
        #[arg(long)]
        sort: Option<String>,
        /// Milestone ID.
        #[arg(long)]
        milestone: Option<i64>,
        /// Label IDs, repeated for each label.
        #[arg(long = "label")]
        labels: Vec<i64>,
        /// Filter by pull request author.
        #[arg(short = 'A', long)]
        author: Option<String>,
        /// Filter by base branch.
        #[arg(long)]
        base: Option<String>,
        /// Filter by head branch.
        #[arg(long)]
        head: Option<String>,
        /// Open the pull request list in a browser.
        #[arg(long)]
        web: bool,
        /// Print pull request data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
    /// Show one pull request.
    View {
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Open the pull request in a browser.
        #[arg(long)]
        web: bool,
        /// Print pull request data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Create a pull request.
    Create {
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Pull request title. Defaults to the current branch name.
        #[arg(short = 't', long)]
        title: Option<String>,
        /// Pull request body.
        #[arg(short = 'b', long)]
        body: Option<String>,
        /// Read the pull request body from a file, or `-` for stdin.
        #[arg(short = 'F', long)]
        body_file: Option<String>,
        /// Base branch. Defaults to the repository default branch.
        #[arg(long)]
        base: Option<String>,
        /// Head branch or `owner:branch`. Defaults to the current branch.
        #[arg(long)]
        head: Option<String>,
        /// Assignees, repeated for each user.
        #[arg(short = 'a', long = "assignee")]
        assignees: Vec<String>,
        /// Labels, repeated for each label.
        #[arg(short = 'l', long = "label")]
        labels: Vec<String>,
        /// Milestone ID.
        #[arg(long)]
        milestone: Option<i64>,
        /// Create the pull request as a draft.
        #[arg(long)]
        draft: bool,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print pull request data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Check out a pull request locally.
    #[command(name = "checkout", alias = "co")]
    Checkout {
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Comment on a pull request.
    Comment {
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Comment body.
        body: Option<String>,
        /// Read the comment body from a file, or `-` for stdin.
        #[arg(short = 'F', long)]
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
    /// Close a pull request.
    Close {
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print pull request data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Reopen a pull request.
    Reopen {
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print pull request data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Merge a pull request.
    Merge {
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Merge method.
        #[arg(long, value_enum, default_value = "merge")]
        method: PullRequestMergeMethod,
        /// Merge commit message.
        #[arg(long)]
        message: Option<String>,
        /// Merge commit title.
        #[arg(short = 't', long)]
        title: Option<String>,
        /// Explicit merge commit ID for manual merges.
        #[arg(long)]
        commit: Option<String>,
        /// Delete the head branch after merging.
        #[arg(long)]
        delete_branch: bool,
        /// Force the merge even if checks have not passed.
        #[arg(long)]
        force: bool,
        /// Queue the merge until checks succeed.
        #[arg(long)]
        when_checks_succeed: bool,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Move a draft pull request to ready for review.
    Ready {
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print pull request data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Submit or inspect a pull request review.
    Review {
        /// Issue or pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Review action.
        #[arg(long, value_enum)]
        action: PullReviewAction,
        /// Review body.
        #[arg(short = 'b', long)]
        body: Option<String>,
        /// Read the review body from a file, or `-` for stdin.
        #[arg(short = 'F', long)]
        body_file: Option<String>,
        /// Commit ID to review.
        #[arg(long)]
        commit: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print review data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show CI status for a pull request.
    Checks {
        /// Pull request number.
        number: i64,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// View a pull request diff.
    Diff {
        /// Pull request number.
        number: i64,
        /// Output a patch instead of a diff.
        #[arg(long)]
        patch: bool,
        /// Include binary file changes.
        #[arg(long)]
        binary: bool,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
        /// Output file.
        #[arg(short = 'o', long)]
        output: Option<String>,
    },
    /// Update a pull request branch.
    UpdateBranch {
        /// Pull request number.
        number: i64,
        /// Rebase the head branch.
        #[arg(long)]
        rebase: bool,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
    /// Lock a pull request.
    Lock {
        /// Pull request number.
        number: i64,
        /// Lock reason.
        #[arg(long)]
        reason: Option<String>,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
    /// Unlock a pull request.
    Unlock {
        /// Pull request number.
        number: i64,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
struct PullRequestCommand {
    #[command(subcommand)]
    command: PullRequestSubcommand,
}

#[derive(clap::ValueEnum, Clone, Copy)]
enum PullRequestMergeMethod {
    Merge,
    Rebase,
    RebaseMerge,
    Squash,
    FastForwardOnly,
    ManuallyMerged,
}

#[derive(clap::ValueEnum, Clone, Copy)]
enum PullReviewAction {
    Approve,
    RequestChanges,
    Comment,
}

fn current_git_branch() -> anyhow::Result<String> {
    let output = ProcessCommand::new("git")
        .args(["branch", "--show-current"])
        .output()
        .context("failed to determine the current Git branch")?;
    if !output.status.success() {
        bail!(
            "git branch --show-current failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    let branch = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if branch.is_empty() {
        bail!("could not determine the current Git branch; use --head");
    }

    Ok(branch)
}

fn git_is_dirty() -> anyhow::Result<bool> {
    let output = ProcessCommand::new("git")
        .args(["status", "--porcelain"])
        .output()
        .context("failed to inspect the Git working tree")?;
    if !output.status.success() {
        bail!(
            "git status --porcelain failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    Ok(!String::from_utf8_lossy(&output.stdout).trim().is_empty())
}

fn render_pull_request(pr: &PullRequest) -> String {
    let labels = pr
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
    let draft_marker = if pr.draft.unwrap_or(false) {
        " [draft]"
    } else {
        ""
    };

    [
        format!(
            "#{number} {title}{draft_marker} [{state}]",
            number = pr.number,
            title = pr.title,
            draft_marker = draft_marker,
            state = pr.state
        ),
        format!(
            "Author: {}",
            pr.user
                .as_ref()
                .and_then(|user| user.login.as_deref())
                .unwrap_or("-")
        ),
        format!(
            "Base: {}",
            pr.base
                .as_ref()
                .map(|base| base.label.as_str())
                .unwrap_or("-")
        ),
        format!(
            "Head: {}",
            pr.head
                .as_ref()
                .map(|head| head.label.as_str())
                .unwrap_or("-")
        ),
        format!(
            "Mergeable: {}",
            pr.mergeable
                .map(|value| value.to_string())
                .unwrap_or_else(|| "-".to_string())
        ),
        format!("Merged: {}", pr.merged.unwrap_or(false)),
        format!("Labels: {labels}"),
        format!("Created: {}", pr.created_at),
        format!("Updated: {}", pr.updated_at),
        format!("URL: {}", pr.html_url),
        pr.body.as_deref().unwrap_or("").to_string(),
    ]
    .join("\n")
}

fn render_pull_request_list(prs: &[PullRequest]) -> String {
    if prs.is_empty() {
        return "No pull requests found.".to_string();
    }

    prs.iter()
        .map(|pr| {
            let draft_marker = if pr.draft.unwrap_or(false) {
                " [draft]"
            } else {
                ""
            };
            format!(
                "#{number} {title}{draft_marker} [{state}]",
                number = pr.number,
                title = pr.title,
                draft_marker = draft_marker,
                state = pr.state
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn render_pull_review(review: &PullReview) -> String {
    [
        format!("Review: {}", review.id),
        format!("State: {}", review.state),
        format!(
            "Author: {}",
            review
                .user
                .as_ref()
                .and_then(|user| user.login.as_deref())
                .unwrap_or("-")
        ),
        format!("URL: {}", review.html_url.as_deref().unwrap_or("-")),
        String::new(),
        review.body.as_deref().unwrap_or("").to_string(),
    ]
    .join("\n")
}

fn pr_filters(
    state: String,
    sort: Option<String>,
    milestone: Option<i64>,
    labels: Vec<i64>,
    author: Option<String>,
    base: Option<String>,
    head: Option<String>,
) -> PullRequestFilters {
    PullRequestFilters {
        state: Some(state),
        sort,
        milestone,
        labels,
        poster: author,
        base,
        head,
    }
}

#[allow(clippy::too_many_arguments)]
fn pr_list(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    filters: PullRequestFilters,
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
            "{}/{owner}/{repo}/pulls",
            client.base_url().trim_end_matches('/')
        );
        open_url(&url)?;
        return Ok(());
    }

    let prs = client.list_pull_requests(&owner, &repo, &filters, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&prs)?);
    } else {
        println!("{}", render_pull_request_list(&prs));
    }

    Ok(())
}

fn pr_view(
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

    let pr = client.get_pull_request(&owner, &repo, number)?;
    if web {
        open_url(&pr.html_url)?;
        return Ok(());
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&pr)?);
    } else {
        println!("{}", render_pull_request(&pr));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn pr_create(
    repository: Option<String>,
    title: Option<String>,
    body: Option<String>,
    body_file: Option<String>,
    base: Option<String>,
    head: Option<String>,
    assignees: Vec<String>,
    labels: Vec<String>,
    milestone: Option<i64>,
    draft: bool,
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

    let repository_info = client.get_repository(&owner, &repo)?;
    let head = match head {
        Some(head) => head,
        None => current_git_branch()
            .context("use --head BRANCH or run inside a Forgejo Git checkout")?,
    };
    let title = title.unwrap_or_else(|| head.clone());
    let base = base.or(repository_info.default_branch).context(
        "no base branch was provided and the repository did not report a default branch",
    )?;
    let body = if body.is_some() || body_file.is_some() || !std::io::stdin().is_terminal() {
        Some(read_text(body, body_file, "pull request body")?)
    } else {
        None
    };
    let label_ids = resolve_label_ids(&labels, &client, &owner, &repo)?;
    let mut payload = CreatePullRequestOption::new(title, base, head);
    payload.body = body;
    payload.assignees = Some(assignees).filter(|assignees| !assignees.is_empty());
    payload.labels = Some(label_ids).filter(|labels| !labels.is_empty());
    payload.milestone = milestone;
    if draft {
        payload.title = format!("WIP: {}", payload.title);
    }

    let pr = client.create_pull_request(&owner, &repo, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&pr)?);
    } else {
        println!("Created #{number}", number = pr.number);
    }

    Ok(())
}

fn pr_checkout(
    repository: Option<String>,
    number: i64,
    remote: Option<String>,
    host: Option<String>,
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

    let pr = client.get_pull_request(&owner, &repo, number)?;
    let head = pr
        .head
        .context("the pull request did not report a head branch")?;
    let branch = format!("forgejo/pr/{number}");

    if git_is_dirty()? {
        bail!(
            "the working tree is dirty; commit or stash changes before checking out a pull request"
        );
    }

    let fetch_status = ProcessCommand::new("git")
        .arg("fetch")
        .arg("origin")
        .arg(format!("+refs/pull/{number}/head:refs/heads/{branch}"))
        .status()
        .context("failed to start git fetch")?;
    if !fetch_status.success() {
        bail!("git fetch exited with {fetch_status}");
    }

    let checkout_status = ProcessCommand::new("git")
        .args(["checkout", &branch])
        .status()
        .context("failed to start git checkout")?;
    if !checkout_status.success() {
        bail!("git checkout exited with {checkout_status}");
    }

    println!("Checked out #{number} as {branch} from {}", head.label);
    Ok(())
}

fn pr_comment(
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

fn pr_set_state(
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

    let payload = EditPullRequestOption {
        state: Some(state.to_string()),
        ..Default::default()
    };
    let pr = client.edit_pull_request(&owner, &repo, number, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&pr)?);
    } else {
        println!("#{number} {state}", number = pr.number, state = pr.state);
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn pr_merge(
    repository: Option<String>,
    number: i64,
    method: PullRequestMergeMethod,
    message: Option<String>,
    title: Option<String>,
    commit: Option<String>,
    delete_branch: bool,
    force: bool,
    when_checks_succeed: bool,
    yes: bool,
    remote: Option<String>,
    host: Option<String>,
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

    if !yes && !confirm(&format!("Merge #{number}? Type yes to confirm:"))? {
        bail!("pull request merge was not confirmed");
    }

    let do_method = match method {
        PullRequestMergeMethod::Merge => "merge",
        PullRequestMergeMethod::Rebase => "rebase",
        PullRequestMergeMethod::RebaseMerge => "rebase-merge",
        PullRequestMergeMethod::Squash => "squash",
        PullRequestMergeMethod::FastForwardOnly => "fast-forward-only",
        PullRequestMergeMethod::ManuallyMerged => "manually-merged",
    };
    let payload = MergePullRequestOption {
        do_method: do_method.to_string(),
        message,
        title,
        merge_commit_id: commit,
        head_commit_id: None,
        delete_branch_after_merge: Some(delete_branch),
        force_merge: Some(force),
        merge_when_checks_succeed: Some(when_checks_succeed),
    };

    client.merge_pull_request(&owner, &repo, number, &payload)?;
    println!("Merged #{number}");
    Ok(())
}

fn pr_ready(
    repository: Option<String>,
    number: i64,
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

    let pr = client.get_pull_request(&owner, &repo, number)?;
    let title = pr
        .title
        .strip_prefix("WIP: ")
        .unwrap_or(pr.title.strip_prefix("Draft: ").unwrap_or(&pr.title));
    let payload = EditPullRequestOption {
        title: Some(title.to_string()),
        ..Default::default()
    };
    let updated = client.edit_pull_request(&owner, &repo, number, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&updated)?);
    } else {
        println!("#{number} is ready for review", number = updated.number);
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render_checks(status: &forgejo::api::CombinedStatus) -> String {
    let statuses = status.statuses.as_deref().unwrap_or_default();
    if statuses.is_empty() {
        return "No checks found.".to_string();
    }

    statuses
        .iter()
        .map(|status| {
            format!(
                "{}\t{}\t{}",
                status.status.as_deref().unwrap_or("-"),
                status.context.as_deref().unwrap_or("-"),
                status.description.as_deref().unwrap_or("-")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn pr_checks(
    number: i64,
    repository: Option<String>,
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

    let pr = client.get_pull_request(&owner, &repo, number)?;
    let reference = pr
        .head
        .map(|head| head.sha)
        .context("pull request did not report a head commit")?;
    let status = client.get_combined_status(&owner, &repo, &reference, 1, 100)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        println!("Combined: {}", status.state.as_deref().unwrap_or("-"));
        println!("{}", render_checks(&status));
    }

    Ok(())
}

fn pr_diff(
    number: i64,
    patch: bool,
    binary: bool,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    output: Option<String>,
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

    let diff = client.get_pull_request_diff(&owner, &repo, number, patch, binary)?;
    match output.map(std::path::PathBuf::from) {
        Some(path) => {
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                std::fs::create_dir_all(parent).context("failed to create output directory")?;
            }
            std::fs::write(&path, diff).context("failed to write pull request diff")?;
            println!(
                "Saved {} diff to {}",
                if patch { "patch" } else { "diff" },
                path.display()
            );
        }
        None => {
            std::io::stdout()
                .write_all(&diff)
                .context("failed to write pull request diff to stdout")?;
        }
    }

    Ok(())
}

fn pr_update_branch(
    number: i64,
    rebase: bool,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    client.update_pull_request_branch(&owner, &repo, number, rebase)?;
    println!("Updated branch on #{number}");
    Ok(())
}

fn pr_lock(
    number: i64,
    reason: Option<String>,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    client.lock_issue(&owner, &repo, number, reason.as_deref())?;
    println!("Locked #{number}");
    Ok(())
}

fn pr_unlock(
    number: i64,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    client.unlock_issue(&owner, &repo, number)?;
    println!("Unlocked #{number}");
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn pr_review(
    repository: Option<String>,
    number: i64,
    action: PullReviewAction,
    body: Option<String>,
    body_file: Option<String>,
    commit: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let body = if body.is_some() || body_file.is_some() {
        Some(read_text(body, body_file, "review body")?)
    } else {
        None
    };
    let event = match action {
        PullReviewAction::Approve => "APPROVED",
        PullReviewAction::RequestChanges => "REQUEST_CHANGES",
        PullReviewAction::Comment => "COMMENT",
    };
    let payload = CreatePullReviewOption {
        event: event.to_string(),
        body,
        commit_id: commit,
        comments: None,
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

    let review = client.create_pull_review(&owner, &repo, number, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&review)?);
    } else {
        println!("{}", render_pull_review(&review));
    }

    Ok(())
}

#[derive(Subcommand)]
enum ReleaseSubcommand {
    /// List releases.
    List {
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Include drafts.
        #[arg(long)]
        draft: bool,
        /// Include pre-releases.
        #[arg(long)]
        prerelease: bool,
        /// Search text.
        #[arg(short = 'S', long)]
        search: Option<String>,
        /// Open the release list in a browser.
        #[arg(long)]
        web: bool,
        /// Print release data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
    /// Show a release.
    View {
        /// Release tag, or `latest` for the most recent release.
        release: String,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Open the release in a browser.
        #[arg(long)]
        web: bool,
        /// Print release data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Create a release.
    Create {
        /// Release tag.
        tag: String,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Release title.
        #[arg(long)]
        name: Option<String>,
        /// Release notes.
        #[arg(long)]
        notes: Option<String>,
        /// Read release notes from a file, or `-` for stdin.
        #[arg(long)]
        notes_file: Option<String>,
        /// Create the release as a draft.
        #[arg(long)]
        draft: bool,
        /// Create the release as a pre-release.
        #[arg(long)]
        prerelease: bool,
        /// Target commit or branch.
        #[arg(long)]
        target: Option<String>,
        /// Upload assets, repeated for each file.
        #[arg(long = "asset")]
        assets: Vec<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print release data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Edit a release.
    Edit {
        /// Existing release tag.
        tag: String,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// New release tag.
        #[arg(long)]
        new_tag: Option<String>,
        /// New release title.
        #[arg(long)]
        name: Option<String>,
        /// New release notes.
        #[arg(long)]
        notes: Option<String>,
        /// Read release notes from a file, or `-` for stdin.
        #[arg(long)]
        notes_file: Option<String>,
        /// Draft state.
        #[arg(long)]
        draft: Option<bool>,
        /// Pre-release state.
        #[arg(long)]
        prerelease: Option<bool>,
        /// Target commit or branch.
        #[arg(long)]
        target: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print release data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Delete a release asset.
    DeleteAsset {
        /// Release tag.
        tag: String,
        /// Asset name or ID.
        asset: String,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
    /// Delete a release.
    Delete {
        /// Release tag.
        tag: String,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Upload release assets.
    Upload {
        /// Release tag.
        tag: String,
        /// Files to upload.
        files: Vec<String>,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Asset name. Only allowed when uploading one file.
        #[arg(long)]
        asset_name: Option<String>,
        /// Replace an existing asset with the same name.
        #[arg(long)]
        overwrite: bool,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print attachment data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Download release assets.
    Download {
        /// Release tag, or `latest` for the most recent release.
        release: String,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Asset name to download. Downloads all assets when omitted.
        #[arg(long)]
        asset: Option<String>,
        /// Output file or directory.
        #[arg(short = 'o', long)]
        output: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
struct ReleaseCommand {
    #[command(subcommand)]
    command: ReleaseSubcommand,
}

fn render_release(release: &Release) -> String {
    [
        format!("Tag: {}", release.tag_name),
        format!("Title: {}", release.name.as_deref().unwrap_or("-")),
        format!("Draft: {}", release.draft.unwrap_or(false)),
        format!("Pre-release: {}", release.prerelease.unwrap_or(false)),
        format!("Created: {}", release.created_at),
        format!("URL: {}", release.html_url.as_deref().unwrap_or("-")),
        release.body.as_deref().unwrap_or("").to_string(),
    ]
    .join("\n")
}

fn render_release_list(releases: &[Release]) -> String {
    if releases.is_empty() {
        return "No releases found.".to_string();
    }

    releases
        .iter()
        .map(|release| {
            let draft_marker = if release.draft.unwrap_or(false) {
                " [draft]"
            } else if release.prerelease.unwrap_or(false) {
                " [pre-release]"
            } else {
                ""
            };
            format!(
                "{tag}{draft_marker} {title}",
                tag = release.tag_name,
                draft_marker = draft_marker,
                title = release.name.as_deref().unwrap_or("-")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn render_attachment(attachment: &Attachment) -> String {
    [
        format!("Asset: {}", attachment.name),
        format!("Size: {}", attachment.size.unwrap_or(0)),
        format!("Downloads: {}", attachment.download_count.unwrap_or(0)),
        format!("URL: {}", attachment.browser_download_url),
    ]
    .join("\n")
}

pub(crate) fn resolve_release(
    client: &ForgejoClient,
    owner: &str,
    repo: &str,
    release: &str,
) -> anyhow::Result<Release> {
    if release.eq_ignore_ascii_case("latest") {
        return Ok(client.get_latest_release(owner, repo)?);
    }

    Ok(client.get_release_by_tag(owner, repo, release)?)
}

#[allow(clippy::too_many_arguments)]
fn release_list(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    draft: bool,
    prerelease: bool,
    search: Option<String>,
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
            "{}/{owner}/{repo}/releases",
            client.base_url().trim_end_matches('/')
        );
        open_url(&url)?;
        return Ok(());
    }

    let mut path = format!("/repos/{owner}/{repo}/releases?");
    if draft {
        path.push_str("draft=true&");
    }
    if prerelease {
        path.push_str("pre-release=true&");
    }
    if let Some(search) = search.filter(|value| !value.trim().is_empty()) {
        path.push_str(&format!(
            "q={}",
            url::form_urlencoded::byte_serialize(search.as_bytes()).collect::<String>()
        ));
        path.push('&');
    }
    path.pop();

    let releases = client.get_page::<Release>(&path, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&releases)?);
    } else {
        println!("{}", render_release_list(&releases));
    }

    Ok(())
}

fn release_view(
    repository: Option<String>,
    release: String,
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

    let release = resolve_release(&client, &owner, &repo, &release)?;
    if web {
        let url = release.html_url.unwrap_or_else(|| {
            format!(
                "{}/{owner}/{repo}/releases/tag/{}",
                client.base_url(),
                release.tag_name
            )
        });
        open_url(&url)?;
        return Ok(());
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&release)?);
    } else {
        println!("{}", render_release(&release));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn release_create(
    repository: Option<String>,
    tag: String,
    name: Option<String>,
    notes: Option<String>,
    notes_file: Option<String>,
    draft: bool,
    prerelease: bool,
    target: Option<String>,
    assets: Vec<String>,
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

    let body = if notes.is_some() || notes_file.is_some() || !std::io::stdin().is_terminal() {
        Some(read_text(notes, notes_file, "release notes")?)
    } else {
        None
    };
    let payload = CreateReleaseOption {
        tag_name: tag.clone(),
        name: Some(name.unwrap_or_else(|| tag.clone())),
        body,
        draft: Some(draft),
        prerelease: Some(prerelease),
        target_commitish: target,
    };
    let release = client.create_release(&owner, &repo, &payload)?;
    for asset in &assets {
        let path = std::path::PathBuf::from(asset);
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .context("asset path has no file name")?;
        client.upload_release_asset(&owner, &repo, release.id, &path, name)?;
    }

    let release = client.get_release(&owner, &repo, release.id)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&release)?);
    } else {
        println!("{}", render_release(&release));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn release_edit(
    repository: Option<String>,
    tag: String,
    new_tag: Option<String>,
    name: Option<String>,
    notes: Option<String>,
    notes_file: Option<String>,
    draft: Option<bool>,
    prerelease: Option<bool>,
    target: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let body = if notes.is_some() || notes_file.is_some() {
        Some(read_text(notes, notes_file, "release notes")?)
    } else {
        None
    };

    if new_tag.is_none()
        && name.is_none()
        && body.is_none()
        && draft.is_none()
        && prerelease.is_none()
        && target.is_none()
    {
        bail!("at least one release field must be changed");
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

    let release = resolve_release(&client, &owner, &repo, &tag)?;
    let payload = EditReleaseOption {
        tag_name: new_tag,
        name,
        body,
        draft,
        prerelease,
        target_commitish: target,
    };
    let updated = client.edit_release(&owner, &repo, release.id, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&updated)?);
    } else {
        println!("{}", render_release(&updated));
    }

    Ok(())
}

fn release_delete_asset(
    tag: String,
    asset: String,
    yes: bool,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    let release = resolve_release(&client, &owner, &repo, &tag)?;
    let assets = release.assets.unwrap_or_default();
    let selected = assets
        .iter()
        .find(|candidate| {
            candidate.name.eq_ignore_ascii_case(&asset) || candidate.id.to_string() == asset
        })
        .with_context(|| format!("asset {asset} was not found"))?;

    if !yes
        && !confirm(&format!(
            "Delete asset {}? Type yes to confirm:",
            selected.name
        ))?
    {
        bail!("asset deletion was not confirmed");
    }

    client.delete_release_asset(&owner, &repo, release.id, selected.id)?;
    println!("Deleted asset {}", selected.name);
    Ok(())
}

fn release_delete(
    repository: Option<String>,
    tag: String,
    yes: bool,
    remote: Option<String>,
    host: Option<String>,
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

    let release = resolve_release(&client, &owner, &repo, &tag)?;
    if !yes && !confirm(&format!("Delete release {tag}? Type yes to confirm:"))? {
        bail!("release deletion was not confirmed");
    }

    client.delete_release(&owner, &repo, release.id)?;
    println!("Deleted release {tag}");
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn release_upload(
    repository: Option<String>,
    tag: String,
    files: Vec<String>,
    asset_name: Option<String>,
    overwrite: bool,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    if files.is_empty() {
        bail!("provide at least one file to upload");
    }

    if asset_name.is_some() && files.len() > 1 {
        bail!("--asset-name can only be used when uploading one file");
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

    let release = resolve_release(&client, &owner, &repo, &tag)?;
    let existing_assets = client.list_release_assets(&owner, &repo, release.id)?;
    let mut attachments = Vec::new();

    for file in files {
        let path = std::path::PathBuf::from(&file);
        if !path.is_file() {
            bail!("asset file does not exist: {file}");
        }

        let name = asset_name
            .clone()
            .or_else(|| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_string)
            })
            .context("asset path has no file name")?;

        if let Some(existing) = existing_assets
            .iter()
            .find(|asset| asset.name.eq_ignore_ascii_case(&name))
        {
            if !overwrite {
                bail!("asset {name} already exists; use --overwrite to replace it");
            }

            client.delete_release_asset(&owner, &repo, release.id, existing.id)?;
        }

        let attachment = client.upload_release_asset(&owner, &repo, release.id, &path, &name)?;
        attachments.push(attachment);
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&attachments)?);
    } else {
        for attachment in attachments {
            println!("{}", render_attachment(&attachment));
        }
    }

    Ok(())
}

fn release_download(
    repository: Option<String>,
    release: String,
    asset: Option<String>,
    output: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    let release = resolve_release(&client, &owner, &repo, &release)?;
    let assets = release.assets.unwrap_or_default();
    if assets.is_empty() {
        bail!("the release has no assets");
    }

    let selected = match asset {
        Some(ref asset) => vec![
            assets
                .iter()
                .find(|candidate| candidate.name.eq_ignore_ascii_case(asset))
                .with_context(|| format!("asset {asset} was not found"))?
                .clone(),
        ],
        None => assets,
    };

    let output_path = output.map(std::path::PathBuf::from);
    let mut saved_paths = Vec::new();
    for attachment in &selected {
        let destination = match &output_path {
            Some(path) if path.is_dir() || (asset.as_ref().is_none() && output_path.is_some()) => {
                path.join(&attachment.name)
            }
            Some(path) if asset.is_some() && selected.len() == 1 => path.clone(),
            Some(path) => bail!(
                "when downloading multiple assets, --output must be a directory: {}",
                path.display()
            ),
            None => std::path::PathBuf::from(&attachment.name),
        };

        if let Some(parent) = destination
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).context("failed to create output directory")?;
        }

        client.download_release_asset(attachment, &destination)?;
        saved_paths.push(destination.display().to_string());
    }

    for path in saved_paths {
        println!("Downloaded {path}");
    }

    Ok(())
}

#[derive(Subcommand)]
enum LabelSubcommand {
    /// List repository labels.
    List {
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Open the label list in a browser.
        #[arg(long)]
        web: bool,
        /// Print label data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "50")]
        limit: u32,
    },
    /// Show a label.
    View {
        /// Label name or ID.
        label: String,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print label data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Create a label.
    Create {
        /// Label name.
        name: String,
        /// Label color in `#RRGGBB` or `RRGGBB` form.
        #[arg(long)]
        color: String,
        /// Label description.
        #[arg(long)]
        description: Option<String>,
        /// Make the label exclusive.
        #[arg(long)]
        exclusive: bool,
        /// Archive the label.
        #[arg(long)]
        archived: bool,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print label data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Edit a label.
    Edit {
        /// Existing label name or ID.
        label: String,
        /// New label name.
        #[arg(long)]
        name: Option<String>,
        /// New label color.
        #[arg(long)]
        color: Option<String>,
        /// New label description.
        #[arg(long)]
        description: Option<String>,
        /// Exclusive state.
        #[arg(long)]
        exclusive: Option<bool>,
        /// Archived state.
        #[arg(long)]
        archived: Option<bool>,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print label data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Delete a label.
    Delete {
        /// Label name or ID.
        label: String,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
struct LabelCommand {
    #[command(subcommand)]
    command: LabelSubcommand,
}

fn render_label(label: &Label) -> String {
    [
        format!("Label: {}", label.name),
        format!("Color: {}", label.color),
        format!(
            "Description: {}",
            label.description.as_deref().unwrap_or("-")
        ),
        format!("Exclusive: {}", label.exclusive.unwrap_or(false)),
        format!("Archived: {}", label.is_archived.unwrap_or(false)),
        format!("URL: {}", label.url.as_deref().unwrap_or("-")),
    ]
    .join("\n")
}

fn render_label_list(labels: &[Label]) -> String {
    if labels.is_empty() {
        return "No labels found.".to_string();
    }

    labels
        .iter()
        .map(|label| format!("[{}] {}", label.color, label.name))
        .collect::<Vec<_>>()
        .join("\n")
}

fn resolve_label(
    client: &ForgejoClient,
    owner: &str,
    repo: &str,
    label: &str,
) -> anyhow::Result<Label> {
    if let Ok(id) = label.parse::<i64>() {
        return Ok(client.get_label(owner, repo, id)?);
    }

    let labels = client.list_repository_labels(owner, repo, 1, 100)?;
    labels
        .into_iter()
        .find(|candidate| candidate.name.eq_ignore_ascii_case(label))
        .with_context(|| format!("label {label} was not found"))
}

#[allow(clippy::too_many_arguments)]
fn label_list(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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
            "{}/{owner}/{repo}/labels",
            client.base_url().trim_end_matches('/')
        );
        open_url(&url)?;
        return Ok(());
    }

    let labels = client.list_repository_labels(&owner, &repo, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&labels)?);
    } else {
        println!("{}", render_label_list(&labels));
    }

    Ok(())
}

fn label_view(
    label: String,
    repository: Option<String>,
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

    let label = resolve_label(&client, &owner, &repo, &label)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&label)?);
    } else {
        println!("{}", render_label(&label));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn label_create(
    name: String,
    color: String,
    description: Option<String>,
    exclusive: bool,
    archived: bool,
    repository: Option<String>,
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

    let payload = CreateLabelOption {
        name,
        color: forgejo::api::normalize_label_color(&color)?,
        description,
        exclusive: Some(exclusive),
        is_archived: Some(archived),
    };
    let label = client.create_label(&owner, &repo, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&label)?);
    } else {
        println!("{}", render_label(&label));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn label_edit(
    label: String,
    name: Option<String>,
    color: Option<String>,
    description: Option<String>,
    exclusive: Option<bool>,
    archived: Option<bool>,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    if name.is_none()
        && color.is_none()
        && description.is_none()
        && exclusive.is_none()
        && archived.is_none()
    {
        bail!("at least one label field must be changed");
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

    let existing = resolve_label(&client, &owner, &repo, &label)?;
    let payload = EditLabelOption {
        name,
        color: color
            .map(|color| forgejo::api::normalize_label_color(&color))
            .transpose()?,
        description,
        exclusive,
        is_archived: archived,
    };
    let updated = client.edit_label(&owner, &repo, existing.id, &payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&updated)?);
    } else {
        println!("{}", render_label(&updated));
    }

    Ok(())
}

fn label_delete(
    label: String,
    yes: bool,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    let existing = resolve_label(&client, &owner, &repo, &label)?;
    if !yes
        && !confirm(&format!(
            "Delete label {}? Type yes to confirm:",
            existing.name
        ))?
    {
        bail!("label deletion was not confirmed");
    }

    client.delete_label(&owner, &repo, existing.id)?;
    println!("Deleted label {}", existing.name);
    Ok(())
}

#[derive(Subcommand)]
enum WorkflowSubcommand {
    /// List workflow files.
    #[command(alias = "ls")]
    List {
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Git reference.
        #[arg(long)]
        reference: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Open the Actions list in a browser.
        #[arg(long)]
        web: bool,
        /// Print workflow data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show a workflow file.
    View {
        /// Workflow file name or path.
        workflow: String,
        /// Git reference.
        #[arg(long)]
        reference: Option<String>,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print workflow metadata and content as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Dispatch a workflow.
    Run {
        /// Workflow file name or path.
        workflow: String,
        /// Git reference.
        #[arg(long)]
        reference: Option<String>,
        /// Workflow input as `key=value`, repeated for each input.
        #[arg(long = "input")]
        inputs: Vec<String>,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
struct WorkflowCommand {
    #[command(subcommand)]
    command: WorkflowSubcommand,
}

#[derive(Subcommand)]
enum RunSubcommand {
    /// List workflow runs.
    #[command(alias = "ls")]
    List {
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Filter by status, repeated for each status.
        #[arg(long = "status")]
        statuses: Vec<String>,
        /// Filter by event, repeated for each event.
        #[arg(long = "event")]
        events: Vec<String>,
        /// Run number.
        #[arg(long)]
        run_number: Option<i64>,
        /// Commit SHA.
        #[arg(long)]
        commit: Option<String>,
        /// Git reference.
        #[arg(long)]
        reference: Option<String>,
        /// Workflow file name.
        #[arg(long)]
        workflow: Option<String>,
        /// Only include runs created at or after this RFC 3339 timestamp.
        #[arg(long)]
        since: Option<String>,
        /// Only include runs created before this RFC 3339 timestamp.
        #[arg(long)]
        before: Option<String>,
        /// Print run data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "50")]
        limit: u32,
    },
    /// Show a workflow run and its jobs.
    View {
        /// Workflow run ID.
        run_id: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Open the run in a browser.
        #[arg(long)]
        web: bool,
        /// Print run and job data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// View or download workflow run logs.
    Logs {
        /// Workflow run ID.
        run_id: i64,
        /// View a single job log instead of downloading all run logs.
        #[arg(long)]
        job: Option<i64>,
        /// Job attempt number.
        #[arg(long)]
        attempt: Option<i64>,
        /// Job step number.
        #[arg(long)]
        step: Option<i64>,
        /// Substring filter for job log lines.
        #[arg(long)]
        query: Option<String>,
        /// Make the log query case-insensitive.
        #[arg(long)]
        ignore_case: bool,
        /// Return job logs as NDJSON.
        #[arg(long)]
        ndjson: bool,
        /// Output file or directory.
        #[arg(short = 'o', long)]
        output: Option<String>,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Poll a workflow run until it reaches a terminal state.
    Watch {
        /// Workflow run ID.
        run_id: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Seconds between polls.
        #[arg(long, default_value = "3")]
        interval: u64,
        /// Stop after this many seconds.
        #[arg(long)]
        timeout: Option<u64>,
    },
    /// Download workflow run artifacts.
    Download {
        /// Workflow run ID.
        run_id: i64,
        /// Artifact name or ID. Downloads all artifacts when omitted.
        #[arg(long)]
        artifact: Option<String>,
        /// Output directory.
        #[arg(short = 'o', long)]
        output: Option<String>,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Cancel a workflow run.
    Cancel {
        /// Workflow run ID.
        run_id: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Delete a workflow run.
    Delete {
        /// Workflow run ID.
        run_id: i64,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Re-run a workflow run.
    Rerun {
        /// Workflow run ID.
        run_id: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
struct RunCommand {
    #[command(subcommand)]
    command: RunSubcommand,
}

fn render_workflow_files(files: &[Content]) -> String {
    if files.is_empty() {
        return "No workflows found.".to_string();
    }

    files
        .iter()
        .map(|file| file.path.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_run(run: &ActionRun) -> String {
    [
        format!("Run: {}", run.id),
        format!("Title: {}", run.title),
        format!("Status: {}", run.status),
        format!("Workflow: {}", run.workflow_id),
        format!("Event: {}", run.trigger_event.as_deref().unwrap_or("-")),
        format!("Reference: {}", run.prettyref.as_deref().unwrap_or("-")),
        format!("Commit: {}", run.commit_sha.as_deref().unwrap_or("-")),
        format!("Created: {}", run.created.as_deref().unwrap_or("-")),
        format!("Started: {}", run.started.as_deref().unwrap_or("-")),
        format!("Stopped: {}", run.stopped.as_deref().unwrap_or("-")),
        format!("URL: {}", run.html_url.as_deref().unwrap_or("-")),
    ]
    .join("\n")
}

fn render_run_list(runs: &[ActionRun]) -> String {
    if runs.is_empty() {
        return "No runs found.".to_string();
    }

    runs.iter()
        .map(|run| {
            format!(
                "#{} {} [{}]",
                run.index_in_repo.unwrap_or(run.id),
                run.title,
                run.status
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_artifact(artifact: &ActionArtifact) -> String {
    [
        format!("Artifact: {}", artifact.name),
        format!("Size: {}", artifact.size_in_bytes),
        format!("URL: {}", artifact.archive_download_url),
    ]
    .join("\n")
}

fn render_run_jobs(jobs: &[ActionRunJob]) -> String {
    if jobs.is_empty() {
        return "No jobs found.".to_string();
    }

    jobs.iter()
        .map(|job| {
            let steps = job
                .steps
                .as_ref()
                .map(|steps| {
                    steps
                        .iter()
                        .map(|step| format!("    {}. {} [{}]", step.number, step.name, step.status))
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            format!("  Job {} {} [{}]\n{}", job.id, job.name, job.status, steps)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn workflow_list(
    repository: Option<String>,
    reference: Option<String>,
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

    if web {
        let url = format!(
            "{}/{owner}/{repo}/actions",
            client.base_url().trim_end_matches('/')
        );
        open_url(&url)?;
        return Ok(());
    }

    let files = client.list_workflow_files(&owner, &repo, reference.as_deref())?;
    if json {
        println!("{}", serde_json::to_string_pretty(&files)?);
    } else {
        println!("{}", render_workflow_files(&files));
    }

    Ok(())
}

fn workflow_view(
    workflow: String,
    reference: Option<String>,
    repository: Option<String>,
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

    let path = if workflow.contains('/') {
        workflow
    } else {
        format!(".forgejo/workflows/{workflow}")
    };
    let file = client.get_workflow_file(&owner, &repo, &path, reference.as_deref())?;
    if json {
        println!("{}", serde_json::to_string_pretty(&file)?);
    } else {
        println!("Path: {}", file.path);
        println!("Size: {}", file.size.unwrap_or(0));
        println!(
            "{}",
            file.content.as_deref().unwrap_or("No inline content.")
        );
    }

    Ok(())
}

fn workflow_run(
    workflow: String,
    reference: Option<String>,
    inputs: Vec<String>,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<()> {
    let mut parsed_inputs = std::collections::BTreeMap::new();
    for input in inputs {
        let (key, value) = input
            .split_once('=')
            .with_context(|| format!("invalid --input value: {input}"))?;
        parsed_inputs.insert(key.trim().to_string(), value.to_string());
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

    let repository_info = client.get_repository(&owner, &repo)?;
    let reference = match reference {
        Some(reference) => reference,
        None => repository_info.default_branch.context(
            "no --reference was provided and the repository did not report a default branch",
        )?,
    };

    let path = if workflow.contains('/') {
        workflow
    } else {
        format!(".forgejo/workflows/{workflow}")
    };
    let payload = DispatchWorkflowOption {
        reference,
        inputs: Some(parsed_inputs),
        return_run_info: Some(true),
    };
    match client.dispatch_workflow(&owner, &repo, &path, &payload)? {
        Some(run) => println!("Dispatched run {}", run.id),
        None => println!("Dispatched workflow"),
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_filters(
    statuses: Vec<String>,
    events: Vec<String>,
    run_number: Option<i64>,
    head_sha: Option<String>,
    reference: Option<String>,
    workflow: Option<String>,
    since: Option<String>,
    before: Option<String>,
) -> ActionRunFilters {
    ActionRunFilters {
        statuses,
        events,
        run_number,
        head_sha,
        reference,
        workflow_id: workflow,
        since,
        before,
    }
}

fn filter_runs_by_time(
    runs: Vec<ActionRun>,
    since: Option<&str>,
    before: Option<&str>,
) -> Vec<ActionRun> {
    runs.into_iter()
        .filter(|run| {
            let created = run.created.as_deref().unwrap_or_default();
            since.is_none_or(|since| created >= since)
                && before.is_none_or(|before| created < before)
        })
        .collect()
}

fn run_list(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    filters: ActionRunFilters,
    json: bool,
    page: u32,
    limit: u32,
) -> anyhow::Result<()> {
    let (client, context) =
        resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context =
                context.context("use --repo OWNER/REPO or run fgj repo set-default OWNER/REPO")?;
            (context.owner, context.repo)
        }
    };

    let runs = client.list_runs(&owner, &repo, &filters, page, limit)?;
    let runs = filter_runs_by_time(runs, filters.since.as_deref(), filters.before.as_deref());
    if json {
        println!("{}", serde_json::to_string_pretty(&runs)?);
    } else {
        println!("{}", render_run_list(&runs));
    }

    Ok(())
}

fn run_view(
    run_id: i64,
    repository: Option<String>,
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

    let run = client.get_run(&owner, &repo, run_id)?;
    if web {
        let url = run.html_url.unwrap_or_else(|| {
            format!("{}/{owner}/{repo}/actions/runs/{run_id}", client.base_url())
        });
        open_url(&url)?;
        return Ok(());
    }

    let jobs = client.list_run_jobs(&owner, &repo, run_id)?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({"run": run, "jobs": jobs}))?
        );
    } else {
        println!("{}", render_run(&run));
        println!("{}", render_run_jobs(&jobs));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_logs(
    run_id: i64,
    job: Option<i64>,
    attempt: Option<i64>,
    step: Option<i64>,
    query: Option<String>,
    ignore_case: bool,
    ndjson: bool,
    output: Option<String>,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    match job {
        Some(job_id) => {
            let options = JobLogOptions {
                attempt,
                step,
                query,
                case_insensitive: ignore_case,
                ndjson,
            };
            let logs = client.get_job_logs(&owner, &repo, job_id, &options)?;

            match output.map(std::path::PathBuf::from) {
                Some(path) => {
                    let destination = if path.is_dir() {
                        path.join(format!("job-{job_id}.log"))
                    } else {
                        path
                    };
                    if let Some(parent) = destination
                        .parent()
                        .filter(|parent| !parent.as_os_str().is_empty())
                    {
                        std::fs::create_dir_all(parent)
                            .context("failed to create output directory")?;
                    }
                    std::fs::write(&destination, logs).context("failed to write job log")?;
                    println!("Saved log to {}", destination.display());
                }
                None => {
                    std::io::stdout()
                        .write_all(&logs)
                        .context("failed to write job log to stdout")?;
                }
            }
        }
        None => {
            if attempt.is_some() || step.is_some() || query.is_some() || ignore_case || ndjson {
                bail!("job log filters require --job");
            }

            let logs = client
                .get_run_logs(&owner, &repo, run_id)
                .context("failed to download run logs")?;
            let destination = output
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(format!("run-{run_id}-logs.zip")));
            let destination = if destination.is_dir() {
                destination.join(format!("run-{run_id}-logs.zip"))
            } else {
                destination
            };

            if let Some(parent) = destination
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                std::fs::create_dir_all(parent).context("failed to create output directory")?;
            }
            std::fs::write(&destination, logs).context("failed to write run log archive")?;
            println!("Saved run logs to {}", destination.display());
        }
    }

    Ok(())
}

fn run_watch(
    run_id: i64,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    interval: u64,
    timeout: Option<u64>,
) -> anyhow::Result<()> {
    if interval == 0 {
        bail!("--interval must be greater than zero");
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

    let started = std::time::Instant::now();
    loop {
        let run = client.get_run(&owner, &repo, run_id)?;
        println!("{} [{}]", run.title, run.status);
        let terminal = matches!(
            run.status.as_str(),
            "success" | "failure" | "cancelled" | "skipped" | "unknown"
        );
        if terminal {
            return Ok(());
        }

        if let Some(timeout) = timeout
            && started.elapsed().as_secs() >= timeout
        {
            bail!("timed out while waiting for run {run_id}");
        }

        std::thread::sleep(std::time::Duration::from_secs(interval));
    }
}

fn run_download(
    run_id: i64,
    artifact: Option<String>,
    output: Option<String>,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    let artifacts = client.list_run_artifacts(&owner, &repo, run_id)?;
    let selected = match artifact {
        Some(artifact) => vec![
            artifacts
                .iter()
                .find(|candidate| {
                    candidate.name.eq_ignore_ascii_case(&artifact)
                        || candidate.id.to_string() == artifact
                })
                .with_context(|| format!("artifact {artifact} was not found"))?
                .clone(),
        ],
        None => artifacts,
    };
    if selected.is_empty() {
        bail!("the run has no artifacts");
    }

    let output_path = output.map(std::path::PathBuf::from);
    for artifact in &selected {
        let destination = match &output_path {
            Some(path) if path.is_dir() || output_path.is_some() && selected.len() > 1 => {
                path.join(&artifact.name)
            }
            Some(path) => path.clone(),
            None => std::path::PathBuf::from(&artifact.name),
        };
        if let Some(parent) = destination
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).context("failed to create output directory")?;
        }

        client.download_artifact(artifact, &destination)?;
        println!("{}", render_artifact(artifact));
        println!("Saved to {}", destination.display());
    }

    Ok(())
}

fn run_cancel(
    run_id: i64,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    client.cancel_run(&owner, &repo, run_id)?;
    println!("Cancelled run {run_id}");
    Ok(())
}

fn run_delete(
    run_id: i64,
    yes: bool,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    if !yes && !confirm(&format!("Delete run {run_id}? Type yes to confirm:"))? {
        bail!("run deletion was not confirmed");
    }

    client.delete_run(&owner, &repo, run_id)?;
    println!("Deleted run {run_id}");
    Ok(())
}

fn run_rerun(
    run_id: i64,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    client.rerun_run(&owner, &repo, run_id)?;
    println!("Re-running run {run_id}");
    Ok(())
}

#[derive(Subcommand)]
enum OrgSubcommand {
    /// List organizations.
    List {
        /// List only organizations of the authenticated user.
        #[arg(long)]
        mine: bool,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print organization data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
    /// Show an organization.
    View {
        /// Organization name.
        organization: String,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Open the organization in a browser.
        #[arg(long)]
        web: bool,
        /// Print organization data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Create an organization.
    Create {
        /// Organization username.
        name: String,
        /// Organization full name.
        #[arg(long)]
        full_name: Option<String>,
        /// Organization description.
        #[arg(long)]
        description: Option<String>,
        /// Organization email.
        #[arg(long)]
        email: Option<String>,
        /// Organization website.
        #[arg(long)]
        website: Option<String>,
        /// Organization location.
        #[arg(long)]
        location: Option<String>,
        /// Organization visibility.
        #[arg(long)]
        visibility: Option<String>,
        /// Allow repository administrators to change team access.
        #[arg(long)]
        repo_admin_change_team_access: bool,
        /// Print organization data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List organization members.
    MemberList {
        /// Organization name.
        organization: String,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print member data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
}

#[derive(Args)]
struct OrgCommand {
    #[command(subcommand)]
    command: OrgSubcommand,
}

#[derive(Subcommand)]
enum UserSubcommand {
    /// Show a user.
    View {
        /// Username, or `me` for the authenticated user.
        user: String,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Open the profile in a browser.
        #[arg(long)]
        web: bool,
        /// Print user data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Search users.
    List {
        /// Search text.
        #[arg(long)]
        query: String,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print user data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
}

#[derive(Args)]
struct UserCommand {
    #[command(subcommand)]
    command: UserSubcommand,
}

#[derive(Subcommand)]
enum SshKeySubcommand {
    /// List SSH keys.
    List {
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print key data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Add an SSH key.
    Add {
        /// Key title.
        #[arg(long)]
        title: String,
        /// SSH public key.
        #[arg(long)]
        key: Option<String>,
        /// Read the SSH public key from a file, or `-` for stdin.
        #[arg(long)]
        key_file: Option<String>,
        /// Make the key read-only.
        #[arg(long)]
        read_only: bool,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print key data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Delete an SSH key.
    Delete {
        /// SSH key ID.
        key_id: i64,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
struct SshKeyCommand {
    #[command(subcommand)]
    command: SshKeySubcommand,
}

#[derive(Subcommand)]
enum GpgKeySubcommand {
    /// List GPG keys.
    List {
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print key data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Add a GPG key.
    Add {
        /// Armored GPG public key.
        #[arg(long)]
        key: Option<String>,
        /// Read the armored GPG public key from a file, or `-` for stdin.
        #[arg(long)]
        key_file: Option<String>,
        /// Armored signature.
        #[arg(long)]
        signature: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print key data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Delete a GPG key.
    Delete {
        /// GPG key ID.
        key_id: i64,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
struct GpgKeyCommand {
    #[command(subcommand)]
    command: GpgKeySubcommand,
}

fn render_organization(organization: &Organization) -> String {
    [
        format!("Organization: {}", organization.username),
        format!(
            "Full name: {}",
            organization.full_name.as_deref().unwrap_or("-")
        ),
        format!(
            "Description: {}",
            organization.description.as_deref().unwrap_or("-")
        ),
        format!(
            "Visibility: {}",
            organization.visibility.as_deref().unwrap_or("-")
        ),
        format!(
            "Website: {}",
            organization.website.as_deref().unwrap_or("-")
        ),
    ]
    .join("\n")
}

fn render_organization_list(organizations: &[Organization]) -> String {
    if organizations.is_empty() {
        return "No organizations found.".to_string();
    }

    organizations
        .iter()
        .map(|organization| organization.username.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_user(user: &User) -> String {
    [
        format!("User: {}", user.login.as_deref().unwrap_or("-")),
        format!("Full name: {}", user.full_name.as_deref().unwrap_or("-")),
        format!(
            "Description: {}",
            user.description.as_deref().unwrap_or("-")
        ),
        format!("Location: {}", user.location.as_deref().unwrap_or("-")),
        format!("Website: {}", user.website.as_deref().unwrap_or("-")),
        format!("URL: {}", user.html_url.as_deref().unwrap_or("-")),
    ]
    .join("\n")
}

fn render_user_list(users: &[User]) -> String {
    if users.is_empty() {
        return "No users found.".to_string();
    }

    users
        .iter()
        .map(|user| user.login.as_deref().unwrap_or("-"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_ssh_key(key: &PublicKey) -> String {
    [
        format!("Key: {}", key.id),
        format!("Title: {}", key.title),
        format!("Fingerprint: {}", key.fingerprint.as_deref().unwrap_or("-")),
        format!("Read only: {}", key.read_only.unwrap_or(false)),
        format!("Verified: {}", key.verified.unwrap_or(false)),
    ]
    .join("\n")
}

fn render_ssh_key_list(keys: &[PublicKey]) -> String {
    if keys.is_empty() {
        return "No SSH keys found.".to_string();
    }

    keys.iter()
        .map(|key| format!("#{} {}", key.id, key.title))
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_gpg_key(key: &GPGKey) -> String {
    [
        format!("Key: {}", key.id),
        format!("Key ID: {}", key.key_id),
        format!("Verified: {}", key.verified.unwrap_or(false)),
        format!("Can sign: {}", key.can_sign.unwrap_or(false)),
        format!("Expires: {}", key.expires_at.as_deref().unwrap_or("-")),
    ]
    .join("\n")
}

fn render_gpg_key_list(keys: &[GPGKey]) -> String {
    if keys.is_empty() {
        return "No GPG keys found.".to_string();
    }

    keys.iter()
        .map(|key| format!("#{} {}", key.id, key.key_id))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn create_client_without_context(
    host: Option<&str>,
    remote: Option<&str>,
) -> anyhow::Result<ForgejoClient> {
    let store = AuthStore::load_default()?;
    let env_host = environment_value("FORGEJO_HOST");
    let auth = forgejo::auth::resolve_auth(
        store.config(),
        host,
        None,
        env_host.as_deref(),
        environment_value("FORGEJO_TOKEN").as_deref(),
    )?;
    let _ = remote;
    ForgejoClient::new(auth).map_err(Into::into)
}

fn expand_alias(config: &forgejo::config::Config, args: &[String]) -> anyhow::Result<Vec<String>> {
    let Some(first) = args.first() else {
        return Ok(Vec::new());
    };

    let is_builtin = Cli::command().get_subcommands().any(|command| {
        command.get_name() == first || command.get_aliases().any(|alias| alias == first)
    });
    if is_builtin {
        return Ok(args.to_vec());
    }

    let Some(alias) = config.alias(first) else {
        return Ok(args.to_vec());
    };
    let mut expanded = shlex::split(alias).context("alias command contained invalid quoting")?;
    if expanded.is_empty() {
        bail!("alias {first} is empty");
    }
    expanded.extend(args[1..].iter().cloned());
    Ok(expanded)
}

fn resolve_alias_args(args: Vec<String>) -> anyhow::Result<Vec<String>> {
    let config = forgejo::config::Config::load_default()?;
    expand_alias(&config, &args)
}

fn org_list(
    mine: bool,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
    page: u32,
    limit: u32,
) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
    let organizations = if mine {
        client.list_authenticated_organizations(page, limit)?
    } else {
        client.list_organizations(page, limit)?
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&organizations)?);
    } else {
        println!("{}", render_organization_list(&organizations));
    }

    Ok(())
}

fn org_view(
    organization: String,
    remote: Option<String>,
    host: Option<String>,
    web: bool,
    json: bool,
) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
    let organization = client.get_organization(&organization)?;
    if web {
        let url = format!("{}/{}", client.base_url(), organization.username);
        open_url(&url)?;
        return Ok(());
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&organization)?);
    } else {
        println!("{}", render_organization(&organization));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn org_create(
    name: String,
    full_name: Option<String>,
    description: Option<String>,
    email: Option<String>,
    website: Option<String>,
    location: Option<String>,
    visibility: Option<String>,
    repo_admin_change_team_access: bool,
    json: bool,
) -> anyhow::Result<()> {
    let client = create_client_without_context(None, None)?;
    let payload = forgejo::api::CreateOrgOption {
        username: name.clone(),
        full_name,
        description,
        email,
        website,
        location,
        visibility,
        repo_admin_change_team_access: Some(repo_admin_change_team_access),
    };
    let organization = client.create_organization(&payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&organization)?);
    } else {
        println!("Created organization {}", organization.username);
    }

    Ok(())
}

fn org_member_list(
    organization: String,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
    page: u32,
    limit: u32,
) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
    let members = client.list_organization_members(&organization, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&members)?);
    } else {
        println!("{}", render_user_list(&members));
    }

    Ok(())
}

fn user_view(
    user: String,
    remote: Option<String>,
    host: Option<String>,
    web: bool,
    json: bool,
) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
    let user = client.get_user(&user)?;
    if web {
        let url = user
            .html_url
            .unwrap_or_else(|| format!("{}/{}", client.base_url(), user.login.unwrap_or_default()));
        open_url(&url)?;
        return Ok(());
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&user)?);
    } else {
        println!("{}", render_user(&user));
    }

    Ok(())
}

fn user_list(
    query: String,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
    page: u32,
    limit: u32,
) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
    let users = client.search_users(&query, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&users)?);
    } else {
        println!("{}", render_user_list(&users));
    }

    Ok(())
}

fn ssh_key_list(remote: Option<String>, host: Option<String>, json: bool) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
    let keys = client.list_ssh_keys()?;
    if json {
        println!("{}", serde_json::to_string_pretty(&keys)?);
    } else {
        println!("{}", render_ssh_key_list(&keys));
    }

    Ok(())
}

fn ssh_key_add(
    title: String,
    key: Option<String>,
    key_file: Option<String>,
    read_only: bool,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let key = read_text(key, key_file, "SSH public key")?;
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
    let payload = forgejo::api::CreateKeyOption {
        title,
        key,
        read_only: Some(read_only),
    };
    let key = client.add_ssh_key(&payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&key)?);
    } else {
        println!("{}", render_ssh_key(&key));
    }

    Ok(())
}

fn ssh_key_delete(
    key_id: i64,
    yes: bool,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
    if !yes && !confirm(&format!("Delete SSH key {key_id}? Type yes to confirm:"))? {
        bail!("SSH key deletion was not confirmed");
    }

    client.delete_ssh_key(key_id)?;
    println!("Deleted SSH key {key_id}");
    Ok(())
}

fn gpg_key_list(remote: Option<String>, host: Option<String>, json: bool) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
    let keys = client.list_gpg_keys()?;
    if json {
        println!("{}", serde_json::to_string_pretty(&keys)?);
    } else {
        println!("{}", render_gpg_key_list(&keys));
    }

    Ok(())
}

fn gpg_key_add(
    key: Option<String>,
    key_file: Option<String>,
    signature: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let key = read_text(key, key_file, "armored GPG public key")?;
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
    let payload = forgejo::api::CreateGPGKeyOption {
        armored_public_key: key,
        armored_signature: signature,
    };
    let key = client.add_gpg_key(&payload)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&key)?);
    } else {
        println!("{}", render_gpg_key(&key));
    }

    Ok(())
}

fn gpg_key_delete(
    key_id: i64,
    yes: bool,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
    if !yes && !confirm(&format!("Delete GPG key {key_id}? Type yes to confirm:"))? {
        bail!("GPG key deletion was not confirmed");
    }

    client.delete_gpg_key(key_id)?;
    println!("Deleted GPG key {key_id}");
    Ok(())
}

#[derive(Subcommand)]
enum NotificationSubcommand {
    /// List notifications.
    List {
        /// Include read notifications.
        #[arg(long)]
        all: bool,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Filter by notification status, repeated for each status.
        #[arg(long = "status")]
        statuses: Vec<String>,
        /// Filter by subject type, repeated for each type.
        #[arg(long = "subject")]
        subjects: Vec<String>,
        /// Only include notifications updated at or after this RFC 3339 timestamp.
        #[arg(long)]
        since: Option<String>,
        /// Only include notifications updated before this RFC 3339 timestamp.
        #[arg(long)]
        before: Option<String>,
        /// Print notification data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
    /// Show a notification.
    View {
        /// Notification thread ID.
        id: i64,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print notification data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Update a notification state.
    Mark {
        /// Notification thread ID.
        id: i64,
        /// New status.
        #[arg(long, default_value = "read")]
        status: String,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print notification data as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Update many notifications.
    MarkAll {
        /// Last read timestamp.
        #[arg(long)]
        last_read_at: Option<String>,
        /// Mark all notifications.
        #[arg(long)]
        all: bool,
        /// Filter by notification status, repeated for each status.
        #[arg(long = "from-status")]
        statuses: Vec<String>,
        /// New status.
        #[arg(long = "to-status", default_value = "read")]
        status: String,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Print notification data as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args)]
struct NotificationCommand {
    #[command(subcommand)]
    command: NotificationSubcommand,
}

#[derive(Subcommand)]
enum SearchSubcommand {
    /// Search repositories.
    Repos {
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Search text.
        #[arg(long)]
        query: Option<String>,
        /// Search only repositories with the query as a topic.
        #[arg(long)]
        topic: Option<bool>,
        /// Include repository descriptions.
        #[arg(long)]
        include_description: Option<bool>,
        /// Only show private repositories.
        #[arg(long)]
        private: Option<bool>,
        /// Only show archived repositories.
        #[arg(long)]
        archived: Option<bool>,
        /// Only show forks.
        #[arg(long)]
        fork: Option<bool>,
        /// Only show templates.
        #[arg(long)]
        template: Option<bool>,
        /// Sort field.
        #[arg(long)]
        sort: Option<String>,
        /// Sort order.
        #[arg(long)]
        order: Option<String>,
        /// Print repository data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
    /// Search issues.
    Issues {
        /// Repository owner.
        #[arg(long)]
        owner: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Search text.
        #[arg(long)]
        query: Option<String>,
        /// Issue state.
        #[arg(short = 's', long, default_value = "open")]
        state: String,
        /// Labels, repeated for each label.
        #[arg(short = 'l', long = "label")]
        labels: Vec<String>,
        /// Milestones, repeated for each milestone.
        #[arg(short = 'm', long = "milestone")]
        milestones: Vec<String>,
        /// Only include issues assigned to the authenticated user.
        #[arg(long)]
        assigned: bool,
        /// Only include issues created by the authenticated user.
        #[arg(long)]
        created: bool,
        /// Only include issues mentioning the authenticated user.
        #[arg(long)]
        mentioned: bool,
        /// Sort field.
        #[arg(long)]
        sort: Option<String>,
        /// Print issue data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
    /// Search pull requests.
    #[command(name = "prs")]
    PullRequests {
        /// Repository owner.
        #[arg(long)]
        owner: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
        /// Search text.
        #[arg(long)]
        query: Option<String>,
        /// Pull request state.
        #[arg(short = 's', long, default_value = "open")]
        state: String,
        /// Labels, repeated for each label.
        #[arg(short = 'l', long = "label")]
        labels: Vec<String>,
        /// Milestones, repeated for each milestone.
        #[arg(short = 'm', long = "milestone")]
        milestones: Vec<String>,
        /// Only include PRs assigned to the authenticated user.
        #[arg(long)]
        assigned: bool,
        /// Only include PRs created by the authenticated user.
        #[arg(long)]
        created: bool,
        /// Only include PRs where review is requested from the authenticated user.
        #[arg(long)]
        review_requested: bool,
        /// Sort field.
        #[arg(long)]
        sort: Option<String>,
        /// Print pull request data as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
}

#[derive(Args)]
struct SearchCommand {
    #[command(subcommand)]
    command: SearchSubcommand,
}

#[derive(Args)]
struct ApiCommand {
    /// Forgejo base URL.
    #[arg(long)]
    host: Option<String>,
    /// API path after `/api/v1`, for example `/user`.
    path: String,
    /// HTTP method.
    #[arg(long, default_value = "get")]
    method: ApiMethod,
    /// Header as `name=value`, repeated for each header.
    #[arg(long = "header")]
    headers: Vec<String>,
    /// Query parameter as `name=value`, repeated for each parameter.
    #[arg(long = "query")]
    queries: Vec<String>,
    /// JSON request body.
    #[arg(long)]
    input: Option<String>,
    /// Print response as formatted JSON.
    #[arg(long)]
    json: bool,
}

#[derive(clap::ValueEnum, Clone, Copy)]
enum ApiMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

fn render_notification(notification: &NotificationThread) -> String {
    let repository = notification
        .repository
        .as_ref()
        .map(|repository| repository.full_name.as_str())
        .unwrap_or("-");
    [
        format!("Notification: {}", notification.id),
        format!("Repository: {repository}"),
        format!("Subject: {}", notification.subject.title),
        format!(
            "Kind: {}",
            notification.subject.kind.as_deref().unwrap_or("-")
        ),
        format!(
            "State: {}",
            notification.subject.state.as_deref().unwrap_or("-")
        ),
        format!("Unread: {}", notification.unread),
        format!("Pinned: {}", notification.pinned),
        format!(
            "URL: {}",
            notification.subject.html_url.as_deref().unwrap_or("-")
        ),
    ]
    .join("\n")
}

fn render_notification_list(notifications: &[NotificationThread]) -> String {
    if notifications.is_empty() {
        return "No notifications found.".to_string();
    }

    notifications
        .iter()
        .map(|notification| {
            format!(
                "#{} {} [{}]",
                notification.id,
                notification.subject.title,
                if notification.unread {
                    "unread"
                } else {
                    "read"
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_key_values(values: &[String], what: &str) -> anyhow::Result<Vec<(String, String)>> {
    values
        .iter()
        .map(|value| {
            value
                .split_once('=')
                .map(|(key, value)| (key.trim().to_string(), value.to_string()))
                .with_context(|| format!("invalid {what}: {value}"))
        })
        .collect()
}

fn api_call(
    host: Option<String>,
    path: String,
    method: ApiMethod,
    headers: Vec<String>,
    queries: Vec<String>,
    input: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    if !path.starts_with('/') {
        bail!("API path must start with /");
    }

    let headers = parse_key_values(&headers, "header")?;
    let queries = parse_key_values(&queries, "query")?;
    let body = input
        .map(|value| serde_json::from_str::<serde_json::Value>(&value))
        .transpose()?;
    let client = create_client_without_context(host.as_deref(), None)?;
    let query = queries
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    let path = if query.is_empty() {
        path
    } else {
        format!("{path}?{query}")
    };
    let method = match method {
        ApiMethod::Get => Method::Get,
        ApiMethod::Post => Method::Post,
        ApiMethod::Put => Method::Put,
        ApiMethod::Patch => Method::Patch,
        ApiMethod::Delete => Method::Delete,
    };

    let response = client.api_request_with_headers_raw(method, &path, &headers, body.as_ref())?;
    if json {
        let body = if response.body.trim().is_empty() {
            "null"
        } else {
            &response.body
        };
        let value: serde_json::Value = serde_json::from_str(body)?;
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        std::io::stdout()
            .write_all(&response.bytes)
            .context("failed to write API response")?;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn notification_list(
    all: bool,
    statuses: Vec<String>,
    subjects: Vec<String>,
    since: Option<String>,
    before: Option<String>,
    host: Option<String>,
    json: bool,
    page: u32,
    limit: u32,
) -> anyhow::Result<()> {
    let filters = NotificationFilters {
        status_types: statuses,
        subject_types: subjects,
        since,
        before,
    };
    let client = create_client_without_context(host.as_deref(), None)?;
    let notifications = client.list_notifications(&filters, all, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&notifications)?);
    } else {
        println!("{}", render_notification_list(&notifications));
    }

    Ok(())
}

fn notification_view(id: i64, host: Option<String>, json: bool) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), None)?;
    let notification = client.get_notification(id)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&notification)?);
    } else {
        println!("{}", render_notification(&notification));
    }

    Ok(())
}

fn notification_mark(
    id: i64,
    status: String,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), None)?;
    let notification = client.mark_notification(id, &status)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&notification)?);
    } else {
        println!("{}", render_notification(&notification));
    }

    Ok(())
}

fn notification_mark_all(
    last_read_at: Option<String>,
    all: bool,
    statuses: Vec<String>,
    status: String,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), None)?;
    let notifications =
        client.mark_notifications(last_read_at.as_deref(), all, &statuses, &status)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&notifications)?);
    } else {
        println!("{}", render_notification_list(&notifications));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn search_repos(
    host: Option<String>,
    query: Option<String>,
    topic: Option<bool>,
    include_description: Option<bool>,
    private: Option<bool>,
    archived: Option<bool>,
    fork: Option<bool>,
    template: Option<bool>,
    sort: Option<String>,
    order: Option<String>,
    json: bool,
    page: u32,
    limit: u32,
) -> anyhow::Result<()> {
    let filters = SearchRepoFilters {
        query,
        topic,
        include_description,
        private,
        archived,
        fork,
        template,
        sort,
        order,
    };
    let client = create_client_without_context(host.as_deref(), None)?;
    let repositories = client.search_repositories(&filters, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&repositories)?);
    } else {
        println!("{}", render_repository_list(&repositories));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn search_issues(
    owner: Option<String>,
    host: Option<String>,
    query: Option<String>,
    state: String,
    labels: Vec<String>,
    milestones: Vec<String>,
    assigned: bool,
    created: bool,
    mentioned: bool,
    sort: Option<String>,
    json: bool,
    page: u32,
    limit: u32,
) -> anyhow::Result<()> {
    let filters = SearchIssueFilters {
        state: Some(state),
        labels,
        milestones,
        search: query,
        issue_type: Some("issues".to_string()),
        since: None,
        before: None,
        assigned,
        created,
        mentioned,
        review_requested: false,
        reviewed: false,
        owner,
        sort,
    };
    let client = create_client_without_context(host.as_deref(), None)?;
    let issues = client.search_issues(&filters, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&issues)?);
    } else {
        println!("{}", render_issue_list(&issues));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn search_pull_requests(
    owner: Option<String>,
    host: Option<String>,
    query: Option<String>,
    state: String,
    labels: Vec<String>,
    milestones: Vec<String>,
    assigned: bool,
    created: bool,
    review_requested: bool,
    sort: Option<String>,
    json: bool,
    page: u32,
    limit: u32,
) -> anyhow::Result<()> {
    let filters = SearchIssueFilters {
        state: Some(state),
        labels,
        milestones,
        search: query,
        issue_type: Some("pulls".to_string()),
        since: None,
        before: None,
        assigned,
        created,
        mentioned: false,
        review_requested,
        reviewed: false,
        owner,
        sort,
    };
    let client = create_client_without_context(host.as_deref(), None)?;
    let prs = client.search_issues(&filters, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&prs)?);
    } else {
        println!("{}", render_issue_list(&prs));
    }

    Ok(())
}

fn status_summary(host: Option<String>, json: bool, page: u32, limit: u32) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), None)?;
    let assigned_issues = client.search_issues(
        &SearchIssueFilters {
            state: Some("open".to_string()),
            issue_type: Some("issues".to_string()),
            assigned: true,
            ..Default::default()
        },
        page,
        limit,
    )?;
    let assigned_prs = client.search_issues(
        &SearchIssueFilters {
            state: Some("open".to_string()),
            issue_type: Some("pulls".to_string()),
            assigned: true,
            ..Default::default()
        },
        page,
        limit,
    )?;
    let review_requested = client.search_issues(
        &SearchIssueFilters {
            state: Some("open".to_string()),
            issue_type: Some("pulls".to_string()),
            review_requested: true,
            ..Default::default()
        },
        page,
        limit,
    )?;
    let unread = client.count_new_notifications()?;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "assigned_issues": assigned_issues,
                "assigned_pull_requests": assigned_prs,
                "review_requested": review_requested,
                "unread_notifications": unread,
            }))?
        );
        return Ok(());
    }

    println!("Unread notifications: {unread}");
    println!("Assigned issues:");
    println!("{}", render_issue_list(&assigned_issues));
    println!("Assigned pull requests:");
    println!("{}", render_issue_list(&assigned_prs));
    println!("Review requested:");
    println!("{}", render_issue_list(&review_requested));

    Ok(())
}

#[derive(Subcommand)]
enum ConfigSubcommand {
    /// Show a config value, or all values when omitted.
    Get {
        /// Config key.
        key: Option<String>,
    },
    /// Set a config value.
    Set {
        /// Config key.
        key: String,
        /// Config value.
        value: String,
    },
}

#[derive(Args)]
struct ConfigCommand {
    #[command(subcommand)]
    command: ConfigSubcommand,
}

#[derive(Subcommand)]
enum AliasSubcommand {
    /// Add or replace an alias.
    #[command(name = "set", alias = "add")]
    Add {
        /// Alias name.
        alias: String,
        /// Command to run.
        command: Vec<String>,
    },
    /// List aliases.
    List,
    /// Remove an alias.
    #[command(name = "delete")]
    Remove {
        /// Alias name.
        alias: String,
    },
}

#[derive(Args)]
struct AliasCommand {
    #[command(subcommand)]
    command: AliasSubcommand,
}

#[derive(Subcommand)]
enum BrowseSubcommand {
    /// Open a repository.
    Repository {
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Open an issue.
    Issue {
        /// Issue number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Open a pull request.
    PullRequest {
        /// Pull request number.
        number: i64,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Open a release.
    Release {
        /// Release tag.
        tag: String,
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Open Actions.
    Actions {
        /// Repository as `owner/name`. Defaults to the current checkout.
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
    /// Open an organization.
    Organization {
        /// Organization name.
        organization: String,
        /// Select a named Git remote.
        #[arg(long)]
        remote: Option<String>,
        /// Forgejo base URL.
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
struct BrowseCommand {
    #[command(subcommand)]
    command: BrowseSubcommand,
}

#[derive(clap::ValueEnum, Clone, Copy)]
enum Shell {
    Bash,
    Zsh,
    Fish,
    Powershell,
}

fn config_get(key: Option<String>) -> anyhow::Result<()> {
    let config = forgejo::config::Config::load_default()?;
    match key {
        Some(key) => match config.get_setting(&key) {
            Some(value) => println!("{value}"),
            None => bail!("config key {key} is not set"),
        },
        None => {
            for (key, value) in &config.settings {
                println!("{key}={value}");
            }
        }
    }

    Ok(())
}

fn config_set(key: String, value: String) -> anyhow::Result<()> {
    let mut config = forgejo::config::Config::load_default()?;
    config.set_setting(&key, &value);
    config.save()?;
    println!("Set {key}");
    Ok(())
}

fn alias_add(alias: String, command: Vec<String>) -> anyhow::Result<()> {
    if command.is_empty() {
        bail!("an alias command is required");
    }

    let mut config = forgejo::config::Config::load_default()?;
    config.set_alias(&alias, &command.join(" "));
    config.save()?;
    println!("Set alias {alias}");
    Ok(())
}

fn alias_list() -> anyhow::Result<()> {
    let config = forgejo::config::Config::load_default()?;
    if config.aliases.is_empty() {
        println!("No aliases configured.");
        return Ok(());
    }

    for (alias, command) in &config.aliases {
        println!("{alias} = {command}");
    }

    Ok(())
}

fn alias_remove(alias: String) -> anyhow::Result<()> {
    let mut config = forgejo::config::Config::load_default()?;
    if !config.remove_alias(&alias) {
        bail!("alias {alias} was not found");
    }

    config.save()?;
    println!("Removed alias {alias}");
    Ok(())
}

fn completion(shell: Shell) -> anyhow::Result<()> {
    let mut command = Cli::command();
    let name = command.get_name().to_string();
    match shell {
        Shell::Bash => clap_complete::generate(
            clap_complete::shells::Shell::Bash,
            &mut command,
            name,
            &mut std::io::stdout(),
        ),
        Shell::Zsh => clap_complete::generate(
            clap_complete::shells::Shell::Zsh,
            &mut command,
            name,
            &mut std::io::stdout(),
        ),
        Shell::Fish => clap_complete::generate(
            clap_complete::shells::Shell::Fish,
            &mut command,
            name,
            &mut std::io::stdout(),
        ),
        Shell::Powershell => clap_complete::generate(
            clap_complete::shells::Shell::PowerShell,
            &mut command,
            name,
            &mut std::io::stdout(),
        ),
    }

    Ok(())
}

fn browse_repository(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<()> {
    let context = resolve_context(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let url = format!("{}/{}/{}", context.host, context.owner, context.repo);
    open_url(&url)
}

fn browse_issue(
    number: i64,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<()> {
    let context = resolve_context(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let url = format!(
        "{}/{}/{}/issues/{number}",
        context.host, context.owner, context.repo
    );
    open_url(&url)
}

fn browse_pr(
    number: i64,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<()> {
    let context = resolve_context(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let url = format!(
        "{}/{}/{}/pulls/{number}",
        context.host, context.owner, context.repo
    );
    open_url(&url)
}

fn browse_release(
    tag: String,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<()> {
    let context = resolve_context(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let url = format!(
        "{}/{}/{}/releases/tag/{tag}",
        context.host, context.owner, context.repo
    );
    open_url(&url)
}

fn browse_actions(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<()> {
    let context = resolve_context(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let url = format!(
        "{}/{}/{}/actions",
        context.host, context.owner, context.repo
    );
    open_url(&url)
}

fn browse_organization(
    organization: String,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<()> {
    let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
    let url = format!("{}/{organization}", client.base_url());
    open_url(&url)
}

fn auth_setup_git(host: Option<String>) -> anyhow::Result<()> {
    let store = AuthStore::load_default()?;
    let host = host
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| environment_value("FORGEJO_HOST"))
        .or_else(|| store.active_host().map(str::to_string))
        .context("no Forgejo host was provided and no active host is configured")?;
    let host = normalize_host(&host)?;

    let helper = format!("!fgj auth credential --host {host}");
    let mut command = ProcessCommand::new("git");
    command
        .args(["config", "--global", "--replace-all"])
        .arg(format!("credential.{host}.helper"))
        .arg(&helper);
    let status = command.status().context("failed to update Git config")?;
    if !status.success() {
        bail!("git config exited with {status}");
    }

    let mut command = ProcessCommand::new("git");
    command
        .args(["config", "--global", "--replace-all"])
        .arg(format!("credential.{host}.username"))
        .arg("forgejo-cli");
    let status = command.status().context("failed to update Git config")?;
    if !status.success() {
        bail!("git config exited with {status}");
    }

    println!("Configured Git credential helper for {host}");
    Ok(())
}

fn auth_credential(host: Option<String>) -> anyhow::Result<()> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .context("failed to read Git credential protocol input")?;
    let fields = input
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect::<std::collections::HashMap<_, _>>();

    let store = AuthStore::load_default()?;
    let host = fields
        .get("host")
        .map(|value| value.to_string())
        .or(host)
        .or_else(|| store.active_host().map(str::to_string))
        .context("no Git credential host was provided")?;
    let host = normalize_host(&host)?;
    if let Some(protocol) = fields.get("protocol")
        && *protocol != "https"
    {
        bail!("Forgejo credential helper only supports HTTPS");
    }

    let auth = forgejo::auth::resolve_auth(
        store.config(),
        Some(&host),
        None,
        environment_value("FORGEJO_HOST").as_deref(),
        environment_value("FORGEJO_TOKEN").as_deref(),
    )?;

    println!("protocol=https");
    println!("host={}", auth.host);
    println!("username=forgejo-cli");
    println!("password={}", auth.token.as_str());
    Ok(())
}

#[derive(Subcommand)]
enum SecretSubcommand {
    /// List repository secrets.
    List {
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
    /// Set a repository secret.
    Set {
        /// Secret name.
        name: String,
        /// Secret value.
        #[arg(short = 'b', long)]
        body: Option<String>,
        /// Read the secret value from a file, or `-` for stdin.
        #[arg(short = 'F', long)]
        body_file: Option<String>,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
    /// Delete a repository secret.
    Delete {
        /// Secret name.
        name: String,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
struct SecretCommand {
    #[command(subcommand)]
    command: SecretSubcommand,
}

#[derive(Subcommand)]
enum VariableSubcommand {
    /// List repository variables.
    List {
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "1")]
        page: u32,
        #[arg(short = 'L', long, default_value = "30")]
        limit: u32,
    },
    /// Show a repository variable.
    Get {
        /// Variable name.
        name: String,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Set a repository variable.
    Set {
        /// Variable name.
        name: String,
        /// Variable value.
        #[arg(short = 'b', long)]
        body: Option<String>,
        /// Read the variable value from a file, or `-` for stdin.
        #[arg(short = 'F', long)]
        body_file: Option<String>,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
    /// Delete a repository variable.
    Delete {
        /// Variable name.
        name: String,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        #[arg(short = 'R', long = "repo")]
        repository: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
struct VariableCommand {
    #[command(subcommand)]
    command: VariableSubcommand,
}

fn secret_list(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    let secrets = client.list_secrets(&owner, &repo, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&secrets)?);
    } else if secrets.is_empty() {
        println!("No secrets found.");
    } else {
        println!(
            "{}",
            secrets
                .iter()
                .map(|secret| secret.name.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    Ok(())
}

fn secret_set(
    name: String,
    body: Option<String>,
    body_file: Option<String>,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<()> {
    let value = read_text(body, body_file, "secret value")?;
    let (client, context) =
        resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context = context.context("no repository context was found")?;
            (context.owner, context.repo)
        }
    };

    client.set_secret(&owner, &repo, &name, value.trim())?;
    println!("Set secret {name}");
    Ok(())
}

fn secret_delete(
    name: String,
    yes: bool,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    if !yes && !confirm(&format!("Delete secret {name}? Type yes to confirm:"))? {
        bail!("secret deletion was not confirmed");
    }

    client.delete_secret(&owner, &repo, &name)?;
    println!("Deleted secret {name}");
    Ok(())
}

fn variable_list(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    let variables = client.list_variables(&owner, &repo, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&variables)?);
    } else if variables.is_empty() {
        println!("No variables found.");
    } else {
        println!(
            "{}",
            variables
                .iter()
                .map(|variable| format!("{}={}", variable.name, variable.data))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    Ok(())
}

fn variable_get(
    name: String,
    repository: Option<String>,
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

    let variable = client.get_variable(&owner, &repo, &name)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&variable)?);
    } else {
        println!("{}={}", variable.name, variable.data);
    }

    Ok(())
}

fn variable_set(
    name: String,
    body: Option<String>,
    body_file: Option<String>,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<()> {
    let value = read_text(body, body_file, "variable value")?;
    let (client, context) =
        resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context = context.context("no repository context was found")?;
            (context.owner, context.repo)
        }
    };

    client.set_variable(&owner, &repo, &name, value.trim())?;
    println!("Set variable {name}");
    Ok(())
}

fn variable_delete(
    name: String,
    yes: bool,
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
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

    if !yes && !confirm(&format!("Delete variable {name}? Type yes to confirm:"))? {
        bail!("variable deletion was not confirmed");
    }

    client.delete_variable(&owner, &repo, &name)?;
    println!("Deleted variable {name}");
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let args = resolve_alias_args(raw_args)?;
    let cli = Cli::parse_from(std::iter::once("fgj".to_owned()).chain(args));

    match cli.command {
        Command::Auth(auth) => match auth.command {
            AuthSubcommand::Login { host, token } => login(host, token),
            AuthSubcommand::Status { host } => status(host),
            AuthSubcommand::Logout { host } => logout(host),
            AuthSubcommand::SetupGit { host } => auth_setup_git(host),
            AuthSubcommand::Credential { host } => auth_credential(host),
        },
        Command::Issue(issue) => match issue.command {
            IssueSubcommand::Status {
                repository,
                remote,
                host,
                json,
            } => issue_status(repository, remote, host, json),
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
            IssueSubcommand::Delete {
                number,
                yes,
                repository,
                remote,
                host,
            } => issue_delete(number, yes, repository, remote, host),
            IssueSubcommand::Lock {
                number,
                reason,
                repository,
                remote,
                host,
            } => issue_lock(number, reason, repository, remote, host),
            IssueSubcommand::Unlock {
                number,
                repository,
                remote,
                host,
            } => issue_unlock(number, repository, remote, host),
            IssueSubcommand::Pin {
                number,
                repository,
                remote,
                host,
            } => issue_pin(number, repository, remote, host),
            IssueSubcommand::Unpin {
                number,
                repository,
                remote,
                host,
            } => issue_unpin(number, repository, remote, host),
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
        Command::PullRequest(pull_request) => match pull_request.command {
            PullRequestSubcommand::Status {
                repository,
                remote,
                host,
                json,
            } => pr_status(repository, remote, host, json),
            PullRequestSubcommand::List {
                repository,
                remote,
                host,
                state,
                sort,
                milestone,
                labels,
                author,
                base,
                head,
                web,
                json,
                page,
                limit,
            } => pr_list(
                repository,
                remote,
                host,
                pr_filters(state, sort, milestone, labels, author, base, head),
                web,
                json,
                page,
                limit,
            ),
            PullRequestSubcommand::View {
                repository,
                number,
                remote,
                host,
                web,
                json,
            } => pr_view(repository, number, remote, host, web, json),
            PullRequestSubcommand::Create {
                repository,
                title,
                body,
                body_file,
                base,
                head,
                assignees,
                labels,
                milestone,
                draft,
                remote,
                host,
                json,
            } => pr_create(
                repository, title, body, body_file, base, head, assignees, labels, milestone,
                draft, remote, host, json,
            ),
            PullRequestSubcommand::Checkout {
                repository,
                number,
                remote,
                host,
            } => pr_checkout(repository, number, remote, host),
            PullRequestSubcommand::Comment {
                repository,
                number,
                body,
                body_file,
                remote,
                host,
                json,
            } => pr_comment(repository, number, body, body_file, remote, host, json),
            PullRequestSubcommand::Close {
                repository,
                number,
                remote,
                host,
                json,
            } => pr_set_state(repository, number, "closed", remote, host, json),
            PullRequestSubcommand::Reopen {
                repository,
                number,
                remote,
                host,
                json,
            } => pr_set_state(repository, number, "open", remote, host, json),
            PullRequestSubcommand::Merge {
                repository,
                number,
                method,
                message,
                title,
                commit,
                delete_branch,
                force,
                when_checks_succeed,
                yes,
                remote,
                host,
            } => pr_merge(
                repository,
                number,
                method,
                message,
                title,
                commit,
                delete_branch,
                force,
                when_checks_succeed,
                yes,
                remote,
                host,
            ),
            PullRequestSubcommand::Ready {
                repository,
                number,
                remote,
                host,
                json,
            } => pr_ready(repository, number, remote, host, json),
            PullRequestSubcommand::Checks {
                number,
                repository,
                remote,
                host,
                json,
            } => pr_checks(number, repository, remote, host, json),
            PullRequestSubcommand::Diff {
                number,
                patch,
                binary,
                repository,
                remote,
                host,
                output,
            } => pr_diff(number, patch, binary, repository, remote, host, output),
            PullRequestSubcommand::UpdateBranch {
                number,
                rebase,
                repository,
                remote,
                host,
            } => pr_update_branch(number, rebase, repository, remote, host),
            PullRequestSubcommand::Lock {
                number,
                reason,
                repository,
                remote,
                host,
            } => pr_lock(number, reason, repository, remote, host),
            PullRequestSubcommand::Unlock {
                number,
                repository,
                remote,
                host,
            } => pr_unlock(number, repository, remote, host),
            PullRequestSubcommand::Review {
                repository,
                number,
                action,
                body,
                body_file,
                commit,
                remote,
                host,
                json,
            } => pr_review(
                repository, number, action, body, body_file, commit, remote, host, json,
            ),
        },
        Command::Release(release) => match release.command {
            ReleaseSubcommand::List {
                repository,
                remote,
                host,
                draft,
                prerelease,
                search,
                web,
                json,
                page,
                limit,
            } => release_list(
                repository, remote, host, draft, prerelease, search, web, json, page, limit,
            ),
            ReleaseSubcommand::View {
                repository,
                release,
                remote,
                host,
                web,
                json,
            } => release_view(repository, release, remote, host, web, json),
            ReleaseSubcommand::Create {
                repository,
                tag,
                name,
                notes,
                notes_file,
                draft,
                prerelease,
                target,
                assets,
                remote,
                host,
                json,
            } => release_create(
                repository, tag, name, notes, notes_file, draft, prerelease, target, assets,
                remote, host, json,
            ),
            ReleaseSubcommand::Edit {
                repository,
                tag,
                new_tag,
                name,
                notes,
                notes_file,
                draft,
                prerelease,
                target,
                remote,
                host,
                json,
            } => release_edit(
                repository, tag, new_tag, name, notes, notes_file, draft, prerelease, target,
                remote, host, json,
            ),
            ReleaseSubcommand::DeleteAsset {
                tag,
                asset,
                yes,
                repository,
                remote,
                host,
            } => release_delete_asset(tag, asset, yes, repository, remote, host),
            ReleaseSubcommand::Delete {
                repository,
                tag,
                yes,
                remote,
                host,
            } => release_delete(repository, tag, yes, remote, host),
            ReleaseSubcommand::Upload {
                repository,
                tag,
                files,
                asset_name,
                overwrite,
                remote,
                host,
                json,
            } => release_upload(
                repository, tag, files, asset_name, overwrite, remote, host, json,
            ),
            ReleaseSubcommand::Download {
                repository,
                release,
                asset,
                output,
                remote,
                host,
            } => release_download(repository, release, asset, output, remote, host),
        },
        Command::Label(label) => match label.command {
            LabelSubcommand::List {
                repository,
                remote,
                host,
                web,
                json,
                page,
                limit,
            } => label_list(repository, remote, host, web, json, page, limit),
            LabelSubcommand::View {
                label,
                repository,
                remote,
                host,
                json,
            } => label_view(label, repository, remote, host, json),
            LabelSubcommand::Create {
                name,
                color,
                description,
                exclusive,
                archived,
                repository,
                remote,
                host,
                json,
            } => label_create(
                name,
                color,
                description,
                exclusive,
                archived,
                repository,
                remote,
                host,
                json,
            ),
            LabelSubcommand::Edit {
                label,
                name,
                color,
                description,
                exclusive,
                archived,
                repository,
                remote,
                host,
                json,
            } => label_edit(
                label,
                name,
                color,
                description,
                exclusive,
                archived,
                repository,
                remote,
                host,
                json,
            ),
            LabelSubcommand::Delete {
                label,
                yes,
                repository,
                remote,
                host,
            } => label_delete(label, yes, repository, remote, host),
        },
        Command::Workflow(workflow) => match workflow.command {
            WorkflowSubcommand::List {
                repository,
                reference,
                remote,
                host,
                web,
                json,
            } => workflow_list(repository, reference, remote, host, web, json),
            WorkflowSubcommand::View {
                workflow,
                reference,
                repository,
                remote,
                host,
                json,
            } => workflow_view(workflow, reference, repository, remote, host, json),
            WorkflowSubcommand::Run {
                workflow,
                reference,
                inputs,
                repository,
                remote,
                host,
            } => workflow_run(workflow, reference, inputs, repository, remote, host),
        },
        Command::Run(run) => match run.command {
            RunSubcommand::List {
                repository,
                remote,
                host,
                statuses,
                events,
                run_number,
                commit,
                reference,
                workflow,
                since,
                before,
                json,
                page,
                limit,
            } => run_list(
                repository,
                remote,
                host,
                run_filters(
                    statuses, events, run_number, commit, reference, workflow, since, before,
                ),
                json,
                page,
                limit,
            ),
            RunSubcommand::View {
                run_id,
                repository,
                remote,
                host,
                web,
                json,
            } => run_view(run_id, repository, remote, host, web, json),
            RunSubcommand::Logs {
                run_id,
                job,
                attempt,
                step,
                query,
                ignore_case,
                ndjson,
                output,
                repository,
                remote,
                host,
            } => run_logs(
                run_id,
                job,
                attempt,
                step,
                query,
                ignore_case,
                ndjson,
                output,
                repository,
                remote,
                host,
            ),
            RunSubcommand::Watch {
                run_id,
                repository,
                remote,
                host,
                interval,
                timeout,
            } => run_watch(run_id, repository, remote, host, interval, timeout),
            RunSubcommand::Download {
                run_id,
                artifact,
                output,
                repository,
                remote,
                host,
            } => run_download(run_id, artifact, output, repository, remote, host),
            RunSubcommand::Cancel {
                run_id,
                repository,
                remote,
                host,
            } => run_cancel(run_id, repository, remote, host),
            RunSubcommand::Delete {
                run_id,
                yes,
                repository,
                remote,
                host,
            } => run_delete(run_id, yes, repository, remote, host),
            RunSubcommand::Rerun {
                run_id,
                repository,
                remote,
                host,
            } => run_rerun(run_id, repository, remote, host),
        },
        Command::Org(org) => match org.command {
            OrgSubcommand::List {
                mine,
                remote,
                host,
                json,
                page,
                limit,
            } => org_list(mine, remote, host, json, page, limit),
            OrgSubcommand::View {
                organization,
                remote,
                host,
                web,
                json,
            } => org_view(organization, remote, host, web, json),
            OrgSubcommand::Create {
                name,
                full_name,
                description,
                email,
                website,
                location,
                visibility,
                repo_admin_change_team_access,
                json,
            } => org_create(
                name,
                full_name,
                description,
                email,
                website,
                location,
                visibility,
                repo_admin_change_team_access,
                json,
            ),
            OrgSubcommand::MemberList {
                organization,
                remote,
                host,
                json,
                page,
                limit,
            } => org_member_list(organization, remote, host, json, page, limit),
        },
        Command::User(user) => match user.command {
            UserSubcommand::View {
                user,
                remote,
                host,
                web,
                json,
            } => user_view(user, remote, host, web, json),
            UserSubcommand::List {
                query,
                remote,
                host,
                json,
                page,
                limit,
            } => user_list(query, remote, host, json, page, limit),
        },
        Command::SshKey(key) => match key.command {
            SshKeySubcommand::List { remote, host, json } => ssh_key_list(remote, host, json),
            SshKeySubcommand::Add {
                title,
                key,
                key_file,
                read_only,
                remote,
                host,
                json,
            } => ssh_key_add(title, key, key_file, read_only, remote, host, json),
            SshKeySubcommand::Delete {
                key_id,
                yes,
                remote,
                host,
            } => ssh_key_delete(key_id, yes, remote, host),
        },
        Command::GpgKey(key) => match key.command {
            GpgKeySubcommand::List { remote, host, json } => gpg_key_list(remote, host, json),
            GpgKeySubcommand::Add {
                key,
                key_file,
                signature,
                remote,
                host,
                json,
            } => gpg_key_add(key, key_file, signature, remote, host, json),
            GpgKeySubcommand::Delete {
                key_id,
                yes,
                remote,
                host,
            } => gpg_key_delete(key_id, yes, remote, host),
        },
        Command::Api(api) => api_call(
            api.host,
            api.path,
            api.method,
            api.headers,
            api.queries,
            api.input,
            api.json,
        ),
        Command::Notification(notification) => match notification.command {
            NotificationSubcommand::List {
                all,
                statuses,
                subjects,
                since,
                before,
                host,
                json,
                page,
                limit,
            } => notification_list(
                all, statuses, subjects, since, before, host, json, page, limit,
            ),
            NotificationSubcommand::View { id, host, json } => notification_view(id, host, json),
            NotificationSubcommand::Mark {
                id,
                status,
                host,
                json,
            } => notification_mark(id, status, host, json),
            NotificationSubcommand::MarkAll {
                last_read_at,
                all,
                statuses,
                status,
                host,
                json,
            } => notification_mark_all(last_read_at, all, statuses, status, host, json),
        },
        Command::Search(search) => match search.command {
            SearchSubcommand::Repos {
                host,
                query,
                topic,
                include_description,
                private,
                archived,
                fork,
                template,
                sort,
                order,
                json,
                page,
                limit,
            } => search_repos(
                host,
                query,
                topic,
                include_description,
                private,
                archived,
                fork,
                template,
                sort,
                order,
                json,
                page,
                limit,
            ),
            SearchSubcommand::Issues {
                owner,
                host,
                query,
                state,
                labels,
                milestones,
                assigned,
                created,
                mentioned,
                sort,
                json,
                page,
                limit,
            } => search_issues(
                owner, host, query, state, labels, milestones, assigned, created, mentioned, sort,
                json, page, limit,
            ),
            SearchSubcommand::PullRequests {
                owner,
                host,
                query,
                state,
                labels,
                milestones,
                assigned,
                created,
                review_requested,
                sort,
                json,
                page,
                limit,
            } => search_pull_requests(
                owner,
                host,
                query,
                state,
                labels,
                milestones,
                assigned,
                created,
                review_requested,
                sort,
                json,
                page,
                limit,
            ),
        },
        Command::Status {
            host,
            json,
            page,
            limit,
        } => status_summary(host, json, page, limit),
        Command::Config(config) => match config.command {
            ConfigSubcommand::Get { key } => config_get(key),
            ConfigSubcommand::Set { key, value } => config_set(key, value),
        },
        Command::Alias(alias) => match alias.command {
            AliasSubcommand::Add { alias, command } => alias_add(alias, command),
            AliasSubcommand::List => alias_list(),
            AliasSubcommand::Remove { alias } => alias_remove(alias),
        },
        Command::Completion { shell } => completion(shell),
        Command::Browse(browse) => match browse.command {
            BrowseSubcommand::Repository {
                repository,
                remote,
                host,
            } => browse_repository(repository, remote, host),
            BrowseSubcommand::Issue {
                number,
                repository,
                remote,
                host,
            } => browse_issue(number, repository, remote, host),
            BrowseSubcommand::PullRequest {
                number,
                repository,
                remote,
                host,
            } => browse_pr(number, repository, remote, host),
            BrowseSubcommand::Release {
                tag,
                repository,
                remote,
                host,
            } => browse_release(tag, repository, remote, host),
            BrowseSubcommand::Actions {
                repository,
                remote,
                host,
            } => browse_actions(repository, remote, host),
            BrowseSubcommand::Organization {
                organization,
                remote,
                host,
            } => browse_organization(organization, remote, host),
        },
        Command::Secret(secret) => match secret.command {
            SecretSubcommand::List {
                repository,
                remote,
                host,
                json,
                page,
                limit,
            } => secret_list(repository, remote, host, json, page, limit),
            SecretSubcommand::Set {
                name,
                body,
                body_file,
                repository,
                remote,
                host,
            } => secret_set(name, body, body_file, repository, remote, host),
            SecretSubcommand::Delete {
                name,
                yes,
                repository,
                remote,
                host,
            } => secret_delete(name, yes, repository, remote, host),
        },
        Command::Variable(variable) => match variable.command {
            VariableSubcommand::List {
                repository,
                remote,
                host,
                json,
                page,
                limit,
            } => variable_list(repository, remote, host, json, page, limit),
            VariableSubcommand::Get {
                name,
                repository,
                remote,
                host,
                json,
            } => variable_get(name, repository, remote, host, json),
            VariableSubcommand::Set {
                name,
                body,
                body_file,
                repository,
                remote,
                host,
            } => variable_set(name, body, body_file, repository, remote, host),
            VariableSubcommand::Delete {
                name,
                yes,
                repository,
                remote,
                host,
            } => variable_delete(name, yes, repository, remote, host),
        },
        Command::Comment(comment) => domains::comment(comment.command),
        Command::PullReview(review) => domains::pull_review(review.command),
        Command::ReleaseAssetRename(rename) => domains::release_rename_asset(
            rename.repository,
            rename.tag,
            rename.asset,
            rename.new_name,
            rename.remote,
            rename.host,
            rename.json,
        ),
        Command::Branch(branch) => domains::branch(branch.command),
        Command::Tag(tag) => domains::tag(tag.command),
        Command::Commit(commit) => domains::commit(commit.command),
        Command::Milestone(milestone) => domains::milestone(milestone.command),
        Command::Collaborator(collaborator) => domains::collaborator(collaborator.command),
        Command::Team(team) => domains::team(team.command),
        Command::Webhook(webhook) => domains::webhook(webhook.command),
        Command::Content(content) => domains::content(content.command),
        Command::Project(project) => domains::project(project.command),
        Command::Package(package) => domains::package(package.command),
        Command::Runner(runner) => domains::runner(runner.command),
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
            RepoSubcommand::Edit {
                repository,
                description,
                homepage,
                default_branch,
                visibility,
                enable_issues,
                enable_projects,
                enable_releases,
                enable_wiki,
                enable_actions,
                template,
                json,
                remote,
                host,
            } => repo_edit(
                repository,
                description,
                homepage,
                default_branch,
                visibility,
                enable_issues,
                enable_projects,
                enable_releases,
                enable_wiki,
                enable_actions,
                template,
                json,
                remote,
                host,
            ),
            RepoSubcommand::Rename {
                new_name,
                repository,
                yes,
                remote,
                host,
                json,
            } => repo_rename(new_name, repository, yes, remote, host, json),
            RepoSubcommand::Sync {
                repository,
                fork,
                mirror,
                remote,
                host,
            } => repo_sync(repository, fork, mirror, remote, host),
            RepoSubcommand::SetDefault {
                repository,
                view,
                unset,
            } => repo_set_default(repository, view, unset),
            RepoSubcommand::ReadFile {
                path,
                reference,
                output,
                json,
                repository,
                remote,
                host,
            } => repo_read_file(path, reference, output, json, repository, remote, host),
            RepoSubcommand::DeployKey { command } => match command {
                DeployKeySubcommand::List {
                    repository,
                    remote,
                    host,
                    json,
                    page,
                    limit,
                } => deploy_key_list(repository, remote, host, json, page, limit),
                DeployKeySubcommand::Add {
                    title,
                    key,
                    key_file,
                    read_only,
                    repository,
                    remote,
                    host,
                    json,
                } => deploy_key_add(
                    title, key, key_file, read_only, repository, remote, host, json,
                ),
                DeployKeySubcommand::Delete {
                    key_id,
                    yes,
                    repository,
                    remote,
                    host,
                } => deploy_key_delete(key_id, yes, repository, remote, host),
            },
            RepoSubcommand::Gitignore { command } => repo_gitignore(command),
            RepoSubcommand::License { command } => repo_license(command),
            RepoSubcommand::ReadDir {
                path,
                reference,
                json,
                repository,
                remote,
                host,
            } => repo_read_dir(path, reference, json, repository, remote, host),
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
                description: None,
                location: None,
                website: None,
                email: None,
                visibility: None,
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
                description: None,
                location: None,
                website: None,
                email: None,
                visibility: None,
            }),
            assignees: Some(vec![User {
                id: 2,
                login: Some("assignee".to_string()),
                full_name: None,
                avatar_url: None,
                html_url: None,
                description: None,
                location: None,
                website: None,
                email: None,
                visibility: None,
            }]),
            labels: Some(vec![forgejo::api::Label {
                id: 1,
                name: "bug".to_string(),
                color: "#ff0000".to_string(),
                description: None,
                exclusive: Some(false),
                is_archived: Some(false),
                url: None,
            }]),
            milestone: Some(forgejo::api::Milestone {
                id: 1,
                title: "v1.0".to_string(),
                description: None,
                due_on: None,
                state: Some("open".to_string()),
                open_issues: Some(1),
                closed_issues: Some(0),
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
                description: None,
                location: None,
                website: None,
                email: None,
                visibility: None,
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

    fn pull_request() -> PullRequest {
        PullRequest {
            id: 1,
            number: 1,
            title: "Test pull request".to_string(),
            state: "open".to_string(),
            body: Some("Pull request body".to_string()),
            user: Some(User {
                id: 1,
                login: Some("octocat".to_string()),
                full_name: None,
                avatar_url: None,
                html_url: None,
                description: None,
                location: None,
                website: None,
                email: None,
                visibility: None,
            }),
            html_url: "https://codeberg.org/owner/repo/pulls/1".to_string(),
            url: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-02T00:00:00Z".to_string(),
            closed_at: None,
            merged_at: None,
            merged: Some(false),
            draft: Some(true),
            mergeable: Some(true),
            merge_commit_sha: None,
            merge_base: None,
            base: Some(forgejo::api::PullRequestBranchInfo {
                label: "main".to_string(),
                reference: "refs/heads/main".to_string(),
                sha: "abc123".to_string(),
                repo_id: 1,
                repo: None,
            }),
            head: Some(forgejo::api::PullRequestBranchInfo {
                label: "feature".to_string(),
                reference: "refs/heads/feature".to_string(),
                sha: "def456".to_string(),
                repo_id: 1,
                repo: None,
            }),
            merged_by: None,
            assignees: None,
            requested_reviewers: None,
            labels: None,
            milestone: None,
            diff_url: None,
            patch_url: None,
            comments: None,
            review_comments: None,
            additions: None,
            deletions: None,
            changed_files: None,
            allow_maintainer_edit: None,
            is_locked: None,
            pin_order: None,
        }
    }

    #[test]
    fn renders_pull_request() {
        let rendered = render_pull_request(&pull_request());
        assert!(rendered.contains("#1 Test pull request [draft] [open]"));
        assert!(rendered.contains("Author: octocat"));
        assert!(rendered.contains("Base: main"));
        assert!(rendered.contains("Head: feature"));
        assert!(rendered.contains("Mergeable: true"));
        assert!(rendered.contains("Pull request body"));
    }

    fn release() -> Release {
        Release {
            id: 1,
            tag_name: "v1.0.0".to_string(),
            name: Some("v1.0.0".to_string()),
            body: Some("First release".to_string()),
            draft: Some(false),
            prerelease: Some(false),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            published_at: None,
            assets: Some(vec![Attachment {
                id: 1,
                name: "binary.zip".to_string(),
                size: Some(1234),
                browser_download_url:
                    "https://codeberg.org/owner/repo/releases/download/v1.0.0/binary.zip"
                        .to_string(),
                created_at: None,
                download_count: Some(0),
                kind: Some("attachment".to_string()),
                uuid: None,
            }]),
            html_url: Some("https://codeberg.org/owner/repo/releases/tag/v1.0.0".to_string()),
            author: None,
            target_commitish: Some("main".to_string()),
            upload_url: None,
            url: None,
            tarball_url: None,
            zipball_url: None,
        }
    }

    #[test]
    fn renders_release() {
        let rendered = render_release(&release());
        assert!(rendered.contains("Tag: v1.0.0"));
        assert!(rendered.contains("Title: v1.0.0"));
        assert!(rendered.contains("Draft: false"));
        assert!(rendered.contains("Pre-release: false"));
        assert!(rendered.contains("First release"));
    }

    fn label() -> Label {
        Label {
            id: 1,
            name: "bug".to_string(),
            color: "#ff0000".to_string(),
            description: Some("Something is broken".to_string()),
            exclusive: Some(false),
            is_archived: Some(false),
            url: Some("https://codeberg.org/owner/repo/labels/1".to_string()),
        }
    }

    #[test]
    fn renders_label() {
        let rendered = render_label(&label());
        assert!(rendered.contains("Label: bug"));
        assert!(rendered.contains("Color: #ff0000"));
        assert!(rendered.contains("Something is broken"));
        assert!(rendered.contains("Exclusive: false"));
        assert!(rendered.contains("Archived: false"));
    }

    fn action_run() -> ActionRun {
        ActionRun {
            id: 1,
            title: "Build".to_string(),
            status: "success".to_string(),
            workflow_id: "build.yml".to_string(),
            index_in_repo: Some(1),
            event: Some("push".to_string()),
            trigger_event: Some("push".to_string()),
            prettyref: Some("refs/heads/main".to_string()),
            commit_sha: Some("abc123".to_string()),
            html_url: Some("https://codeberg.org/owner/repo/actions/runs/1".to_string()),
            created: Some("2026-01-01T00:00:00Z".to_string()),
            started: Some("2026-01-01T00:00:01Z".to_string()),
            stopped: Some("2026-01-01T00:01:00Z".to_string()),
            updated: Some("2026-01-01T00:01:00Z".to_string()),
            duration: Some(59000000000),
            is_fork_pull_request: Some(false),
            need_approval: Some(false),
            is_ref_deleted: Some(false),
            trigger_user: None,
            repository: None,
        }
    }

    fn organization() -> Organization {
        Organization {
            id: 1,
            username: "group".to_string(),
            full_name: Some("Group".to_string()),
            description: Some("Organization".to_string()),
            email: Some("group@example.com".to_string()),
            website: Some("https://group.example".to_string()),
            location: Some("Everywhere".to_string()),
            visibility: Some("public".to_string()),
            avatar_url: None,
            created: None,
        }
    }

    fn ssh_key() -> PublicKey {
        PublicKey {
            id: 1,
            title: "laptop".to_string(),
            key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ1".to_string(),
            fingerprint: Some("SHA256:abc".to_string()),
            read_only: Some(false),
            verified: Some(true),
            created_at: None,
            updated_at: None,
            url: None,
        }
    }

    fn gpg_key() -> GPGKey {
        GPGKey {
            id: 1,
            key_id: "ABCDEF01".to_string(),
            public_key: None,
            verified: Some(true),
            can_sign: Some(true),
            can_encrypt_comms: Some(true),
            can_encrypt_storage: Some(true),
            can_certify: Some(true),
            created_at: None,
            expires_at: None,
        }
    }

    fn notification() -> NotificationThread {
        NotificationThread {
            id: 1,
            unread: true,
            pinned: false,
            subject: forgejo::api::NotificationSubject {
                title: "Test issue".to_string(),
                state: Some("open".to_string()),
                kind: Some("Issue".to_string()),
                url: None,
                html_url: Some("https://codeberg.org/owner/repo/issues/1".to_string()),
                latest_comment_url: None,
                latest_comment_html_url: None,
            },
            repository: Some(repository()),
            updated_at: None,
            url: None,
        }
    }

    #[test]
    fn renders_notification() {
        let notification = notification();
        let rendered = render_notification(&notification);
        assert!(rendered.contains("Notification: 1"));
        assert!(rendered.contains("Repository: owner/repo"));
        assert!(rendered.contains("Subject: Test issue"));
        assert!(rendered.contains("Unread: true"));

        assert_eq!(
            render_notification_list(&[notification]),
            "#1 Test issue [unread]"
        );
        assert_eq!(render_notification_list(&[]), "No notifications found.");
    }

    #[test]
    fn renders_user_and_org_types() {
        let organization = organization();
        let rendered = render_organization(&organization);
        assert!(rendered.contains("Organization: group"));
        assert!(rendered.contains("Full name: Group"));
        assert_eq!(render_organization_list(&[organization]), "group");
        assert_eq!(render_organization_list(&[]), "No organizations found.");

        let mut user = User {
            id: 1,
            login: Some("octocat".to_string()),
            full_name: Some("Octo Cat".to_string()),
            avatar_url: None,
            html_url: Some("https://codeberg.org/octocat".to_string()),
            description: None,
            location: Some("The Internet".to_string()),
            website: Some("https://octocat.example".to_string()),
            email: None,
            visibility: Some("public".to_string()),
        };
        let rendered = render_user(&user);
        assert!(rendered.contains("User: octocat"));
        assert!(rendered.contains("Location: The Internet"));
        assert_eq!(render_user_list(&[user.clone()]), "octocat");
        assert_eq!(render_user_list(&[]), "No users found.");

        let rendered = render_ssh_key(&ssh_key());
        assert!(rendered.contains("Key: 1"));
        assert!(rendered.contains("Title: laptop"));
        assert!(rendered.contains("Verified: true"));
        assert_eq!(render_ssh_key_list(&[ssh_key()]), "#1 laptop");
        assert_eq!(render_ssh_key_list(&[]), "No SSH keys found.");

        let rendered = render_gpg_key(&gpg_key());
        assert!(rendered.contains("Key: 1"));
        assert!(rendered.contains("Key ID: ABCDEF01"));
        assert!(rendered.contains("Can sign: true"));
        assert_eq!(render_gpg_key_list(&[gpg_key()]), "#1 ABCDEF01");
        assert_eq!(render_gpg_key_list(&[]), "No GPG keys found.");

        user.login = None;
        assert_eq!(render_user_list(&[user]), "-");
    }

    #[test]
    fn renders_actions() {
        let file = Content {
            name: "build.yml".to_string(),
            path: ".forgejo/workflows/build.yml".to_string(),
            kind: Some("file".to_string()),
            entry_type: "file".to_string(),
            content: Some("name: Build".to_string()),
            encoding: None,
            download_url: None,
            html_url: None,
            size: Some(12),
            sha: None,
        };
        assert_eq!(
            render_workflow_files(&[file]),
            ".forgejo/workflows/build.yml"
        );
        assert_eq!(render_workflow_files(&[]), "No workflows found.");

        let run = action_run();
        let rendered = render_run(&run);
        assert!(rendered.contains("Run: 1"));
        assert!(rendered.contains("Title: Build"));
        assert!(rendered.contains("Status: success"));
        assert!(rendered.contains("Workflow: build.yml"));

        assert_eq!(render_run_list(&[run]), "#1 Build [success]");
        assert_eq!(render_run_list(&[]), "No runs found.");
    }

    #[test]
    fn renders_label_list() {
        assert_eq!(render_label_list(&[label()]), "[#ff0000] bug");
        assert_eq!(render_label_list(&[]), "No labels found.");
    }

    #[test]
    fn renders_release_list_and_attachment() {
        assert_eq!(render_release_list(&[release()]), "v1.0.0 v1.0.0");
        assert_eq!(render_release_list(&[]), "No releases found.");

        let attachment = release().assets.unwrap().remove(0);
        let rendered = render_attachment(&attachment);
        assert!(rendered.contains("Asset: binary.zip"));
        assert!(rendered.contains("Size: 1234"));
        assert!(rendered.contains("Downloads: 0"));
    }

    #[test]
    fn renders_pull_request_list() {
        assert_eq!(
            render_pull_request_list(&[pull_request()]),
            "#1 Test pull request [draft] [open]"
        );
        assert_eq!(render_pull_request_list(&[]), "No pull requests found.");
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

#[cfg(test)]
mod cli_tests {
    use clap_complete::Shell as CompleteShell;

    use super::*;

    #[test]
    fn command_tree_and_completions_are_valid() {
        for shell in [
            CompleteShell::Bash,
            CompleteShell::Zsh,
            CompleteShell::Fish,
            CompleteShell::PowerShell,
        ] {
            let mut buffer = Vec::new();
            let mut command = Cli::command();
            let name = command.get_name().to_string();
            clap_complete::generate(shell, &mut command, name, &mut buffer);
            assert!(!buffer.is_empty());
        }

        Cli::command().debug_assert();
    }

    #[test]
    fn expands_non_builtin_aliases_and_passes_arguments() {
        let mut config = forgejo::config::Config::default();
        config.set_alias("co", "pr checkout");
        let args = expand_alias(
            &config,
            &["co".to_string(), "42".to_string(), "--json".to_string()],
        )
        .unwrap();
        assert_eq!(args, ["pr", "checkout", "42", "--json"]);
    }

    #[test]
    fn builtin_commands_win_over_aliases() {
        let mut config = forgejo::config::Config::default();
        config.set_alias("pr", "issue list");
        let args = expand_alias(&config, &["pr".to_string(), "list".to_string()]).unwrap();
        assert_eq!(args, ["pr", "list"]);
    }
}
