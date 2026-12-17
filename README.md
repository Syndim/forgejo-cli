# Forgejo CLI

`fgj` is a command-line client for Forgejo. Use it to work with repositories,
issues, pull requests, releases, and Actions from your terminal.

## Install with mise

With [mise installed](https://mise.jdx.dev/installing-mise.html), add `fgj` to your global tool
configuration and check the installed version.

```sh
mise use -g github:Syndim/forgejo-cli@0.1.0
mise exec -- fgj --version
```

If mise is activated in your shell, you can run `fgj` directly.

Download prebuilt archives from [GitHub Releases](https://github.com/Syndim/forgejo-cli/releases) for Linux (x86-64),
macOS (Intel and Apple Silicon), and Windows (x86-64 and ARM64).

## Get started

Create a personal access token on your Forgejo instance, then log in. Replace
`forgejo.example` with your instance's hostname. The CLI prompts for the token.

```sh
fgj auth login --hostname https://forgejo.example
fgj auth status
```

From a local Git checkout with a Forgejo remote, you can omit `--repo`. Use
`--repo owner/name` to select a repository explicitly.

```sh
fgj repo view
fgj issue list --repo owner/name
fgj pr list --repo owner/name --json
```

Run `fgj --help` to see all commands or `fgj pr --help` to explore a command
group.

## Build from source

```sh
cargo build --locked --release --bin fgj
cargo test --locked --workspace
```

The release binary is `target/release/fgj` (`target/release/fgj.exe` on Windows).
