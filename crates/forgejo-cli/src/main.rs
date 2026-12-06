use clap::Parser;

#[derive(Parser)]
#[command(
    name = "forgejo",
    version = forgejo_cli_core::VERSION,
    about = "Command-line client for Forgejo",
    long_about = None
)]
struct Cli;

fn main() {
    Cli::parse();
}
