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

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::Auth(auth) => match auth.command {
            AuthSubcommand::Login { host, token } => login(host, token),
            AuthSubcommand::Status { host } => status(host),
            AuthSubcommand::Logout { host } => logout(host),
        },
    }
}
