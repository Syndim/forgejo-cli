use std::io::{Read, Write};
use std::path::PathBuf;

use anyhow::{Context, bail};
use base64::Engine;
use clap::{Args, Subcommand};
use forgejo::api::{ForgejoClient, Method};
use serde_json::Value;

use crate::{
    confirm, create_client_without_context, read_text, render_attachment, render_comment,
    render_pull_review, resolve_client,
};

pub fn print_json(value: &Value, json: bool) -> anyhow::Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(value)?);
    } else {
        println!("{}", value);
    }
    Ok(())
}

fn page_query(page: u32, limit: u32) -> String {
    format!("page={page}&limit={limit}")
}

fn resolve_repo(
    repository: Option<String>,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<(ForgejoClient, String, String)> {
    let (client, context) =
        resolve_client(repository.as_deref(), host.as_deref(), remote.as_deref())?;
    let (owner, repo) = match repository {
        Some(repository) => forgejo::context::parse_repo_slug(&repository)?,
        None => {
            let context =
                context.context("no repository context was found; use --repo OWNER/REPO")?;
            (context.owner, context.repo)
        }
    };
    Ok((client, owner, repo))
}

fn json_request(
    client: &ForgejoClient,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> anyhow::Result<Value> {
    client
        .api_request_with_headers(method, path, &[], body)
        .map_err(Into::into)
}

fn raw_request(client: &ForgejoClient, method: Method, path: &str) -> anyhow::Result<Vec<u8>> {
    let response = client.api_request_with_headers_raw(method, path, &[], None)?;
    Ok(response.bytes)
}

pub fn issue_comment_list(
    repository: Option<String>,
    number: i64,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
    page: u32,
    limit: u32,
) -> anyhow::Result<()> {
    let (client, owner, repo) = resolve_repo(repository, remote, host)?;
    let comments = client.list_issue_comments(&owner, &repo, number, page, limit)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&comments)?);
    } else if comments.is_empty() {
        println!("No comments found.");
    } else {
        println!(
            "{}",
            comments
                .iter()
                .map(render_comment)
                .collect::<Vec<_>>()
                .join("\n---\n")
        );
    }
    Ok(())
}

pub fn issue_comment_view(
    repository: Option<String>,
    _number: i64,
    comment_id: i64,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let (client, owner, repo) = resolve_repo(repository, remote, host)?;
    let comment = client.get_issue_comment(&owner, &repo, comment_id)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&comment)?);
    } else {
        println!("{}", render_comment(&comment));
    }
    Ok(())
}

pub fn issue_comment_edit(
    repository: Option<String>,
    comment_id: i64,
    body: Option<String>,
    body_file: Option<String>,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let (client, owner, repo) = resolve_repo(repository, remote, host)?;
    let body = read_text(body, body_file, "comment body")?;
    let comment = client.edit_issue_comment(&owner, &repo, comment_id, &body)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&comment)?);
    } else {
        println!("{}", render_comment(&comment));
    }
    Ok(())
}

pub fn issue_comment_delete(
    repository: Option<String>,
    comment_id: i64,
    yes: bool,
    remote: Option<String>,
    host: Option<String>,
) -> anyhow::Result<()> {
    let (client, owner, repo) = resolve_repo(repository, remote, host)?;
    if !yes
        && !confirm(&format!(
            "Delete comment {comment_id}? Type yes to confirm:"
        ))?
    {
        bail!("comment deletion was not confirmed");
    }
    client.delete_issue_comment(&owner, &repo, comment_id)?;
    println!("Deleted comment {comment_id}");
    Ok(())
}

pub fn pull_review_list(
    repository: Option<String>,
    number: i64,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let (client, owner, repo) = resolve_repo(repository, remote, host)?;
    let reviews = client.list_pull_reviews(&owner, &repo, number)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&reviews)?);
    } else if reviews.is_empty() {
        println!("No reviews found.");
    } else {
        println!(
            "{}",
            reviews
                .iter()
                .map(render_pull_review)
                .collect::<Vec<_>>()
                .join("\n---\n")
        );
    }
    Ok(())
}

pub fn pull_review_view(
    repository: Option<String>,
    number: i64,
    review_id: i64,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let (client, owner, repo) = resolve_repo(repository, remote, host)?;
    let review = client.get_pull_review(&owner, &repo, number, review_id)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&review)?);
    } else {
        println!("{}", render_pull_review(&review));
    }
    Ok(())
}

pub fn release_rename_asset(
    repository: Option<String>,
    tag: String,
    asset: String,
    new_name: String,
    remote: Option<String>,
    host: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let (client, owner, repo) = resolve_repo(repository, remote, host)?;
    let release = crate::resolve_release(&client, &owner, &repo, &tag)?;
    let assets = client.list_release_assets(&owner, &repo, release.id)?;
    let selected = assets
        .iter()
        .find(|candidate| {
            candidate.name.eq_ignore_ascii_case(&asset) || candidate.id.to_string() == asset
        })
        .cloned()
        .context("asset was not found")?;
    let attachment = client.edit_release_asset(
        &owner,
        &repo,
        release.id,
        selected.id,
        &forgejo::api::EditAttachmentOption {
            name: Some(new_name),
        },
    )?;
    if json {
        println!("{}", serde_json::to_string_pretty(&attachment)?);
    } else {
        println!("{}", render_attachment(&attachment));
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum BranchSubcommand {
    List {
        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    View {
        branch: String,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Create {
        branch: String,

        #[arg(long)]
        source: Option<String>,

        #[arg(long)]
        commit: Option<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Rename {
        branch: String,
        new_name: String,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Delete {
        branch: String,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
pub struct BranchCommand {
    #[command(subcommand)]
    pub command: BranchSubcommand,
}

pub fn branch(command: BranchSubcommand) -> anyhow::Result<()> {
    match command {
        BranchSubcommand::List {
            repository,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/repos/{owner}/{repo}/branches?{}", page_query(page, limit)),
                None,
            )?;
            print_json(&value, json)
        }
        BranchSubcommand::View {
            branch,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/repos/{owner}/{repo}/branches/{branch}"),
                None,
            )?;
            print_json(&value, json)
        }
        BranchSubcommand::Create {
            branch,
            source,
            commit,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let mut body = serde_json::json!({"new_branch_name": branch});
            if let Some(source) = source {
                body["old_branch_name"] = Value::String(source);
            }
            if let Some(commit) = commit {
                body["old_commit_id"] = Value::String(commit);
            }
            let value = json_request(
                &client,
                Method::Post,
                &format!("/repos/{owner}/{repo}/branches"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
        BranchSubcommand::Rename {
            branch,
            new_name,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let body = serde_json::json!({"new_branch_name": new_name});
            let value = json_request(
                &client,
                Method::Patch,
                &format!("/repos/{owner}/{repo}/branches/{branch}"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
        BranchSubcommand::Delete {
            branch,
            yes,
            repository,
            remote,
            host,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            if !yes && !confirm(&format!("Delete branch {branch}? Type yes to confirm:"))? {
                bail!("branch deletion was not confirmed");
            }
            client.api_request(
                Method::Delete,
                &format!("/repos/{owner}/{repo}/branches/{branch}"),
                None,
            )?;
            println!("Deleted branch {branch}");
            Ok(())
        }
    }
}

#[derive(Subcommand)]
pub enum TagSubcommand {
    List {
        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    View {
        tag: String,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Create {
        tag: String,

        #[arg(long)]
        message: Option<String>,

        #[arg(long)]
        target: Option<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Delete {
        tag: String,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
pub struct TagCommand {
    #[command(subcommand)]
    pub command: TagSubcommand,
}

pub fn tag(command: TagSubcommand) -> anyhow::Result<()> {
    match command {
        TagSubcommand::List {
            repository,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/repos/{owner}/{repo}/tags?{}", page_query(page, limit)),
                None,
            )?;
            print_json(&value, json)
        }
        TagSubcommand::View {
            tag,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/repos/{owner}/{repo}/tags/{tag}"),
                None,
            )?;
            print_json(&value, json)
        }
        TagSubcommand::Create {
            tag,
            message,
            target,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let mut body = serde_json::json!({"tag_name": tag});
            if let Some(message) = message {
                body["message"] = Value::String(message);
            }
            if let Some(target) = target {
                body["target_commitish"] = Value::String(target);
            }
            let value = json_request(
                &client,
                Method::Post,
                &format!("/repos/{owner}/{repo}/tags"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
        TagSubcommand::Delete {
            tag,
            yes,
            repository,
            remote,
            host,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            if !yes && !confirm(&format!("Delete tag {tag}? Type yes to confirm:"))? {
                bail!("tag deletion was not confirmed");
            }
            client.api_request(
                Method::Delete,
                &format!("/repos/{owner}/{repo}/tags/{tag}"),
                None,
            )?;
            println!("Deleted tag {tag}");
            Ok(())
        }
    }
}

#[derive(Subcommand)]
pub enum CommitSubcommand {
    List {
        #[arg(long)]
        reference: Option<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    View {
        sha: String,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Diff {
        sha: String,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        output: Option<String>,
    },
    Status {
        sha: String,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
}

#[derive(Args)]
pub struct CommitCommand {
    #[command(subcommand)]
    pub command: CommitSubcommand,
}

pub fn commit(command: CommitSubcommand) -> anyhow::Result<()> {
    match command {
        CommitSubcommand::List {
            reference,
            repository,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let query = reference
                .as_deref()
                .map(|sha| format!("sha={sha}&"))
                .unwrap_or_default();
            let value = json_request(
                &client,
                Method::Get,
                &format!(
                    "/repos/{owner}/{repo}/commits?{query}{}",
                    page_query(page, limit)
                ),
                None,
            )?;
            print_json(&value, json)
        }
        CommitSubcommand::View {
            sha,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/repos/{owner}/{repo}/git/commits/{sha}"),
                None,
            )?;
            print_json(&value, json)
        }
        CommitSubcommand::Diff {
            sha,
            repository,
            remote,
            host,
            output,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let bytes = raw_request(
                &client,
                Method::Get,
                &format!("/repos/{owner}/{repo}/git/commits/{sha}.diff"),
            )?;
            match output.map(PathBuf::from) {
                Some(path) => {
                    std::fs::write(&path, bytes).context("failed to write commit diff")?
                }
                None => std::io::stdout()
                    .write_all(&bytes)
                    .context("failed to write commit diff to stdout")?,
            }
            Ok(())
        }
        CommitSubcommand::Status {
            sha,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/repos/{owner}/{repo}/commits/{sha}/status"),
                None,
            )?;
            print_json(&value, json)
        }
    }
}

#[derive(Subcommand)]
pub enum MilestoneSubcommand {
    List {
        #[arg(long)]
        state: Option<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    View {
        milestone: String,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Create {
        title: String,

        #[arg(long)]
        description: Option<String>,

        #[arg(long)]
        due_on: Option<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Edit {
        milestone: i64,

        #[arg(long)]
        title: Option<String>,

        #[arg(long)]
        description: Option<String>,

        #[arg(long)]
        due_on: Option<String>,

        #[arg(long)]
        state: Option<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Delete {
        milestone: i64,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
pub struct MilestoneCommand {
    #[command(subcommand)]
    pub command: MilestoneSubcommand,
}

fn milestone_path(owner: &str, repo: &str, milestone: &str) -> String {
    format!("/repos/{owner}/{repo}/milestones/{milestone}")
}

pub fn milestone(command: MilestoneSubcommand) -> anyhow::Result<()> {
    match command {
        MilestoneSubcommand::List {
            state,
            repository,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let query = state
                .as_deref()
                .map(|state| format!("state={state}&"))
                .unwrap_or_default();
            let milestones = client.list_milestones(
                &owner,
                &repo,
                &format!("{query}{}", page_query(page, limit)),
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&milestones)?);
            } else if milestones.is_empty() {
                println!("No milestones found.");
            } else {
                println!(
                    "{}",
                    milestones
                        .iter()
                        .map(|m| format!("#{} {}", m.id, m.title))
                        .collect::<Vec<_>>()
                        .join("\n")
                );
            }
            Ok(())
        }
        MilestoneSubcommand::View {
            milestone,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &milestone_path(&owner, &repo, &milestone),
                None,
            )?;
            print_json(&value, json)
        }
        MilestoneSubcommand::Create {
            title,
            description,
            due_on,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let payload = forgejo::api::CreateMilestoneOption {
                title,
                description,
                due_on,
                state: None,
            };
            let milestone = client.create_milestone(&owner, &repo, &payload)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&milestone)?);
            } else {
                println!("Created milestone #{}", milestone.id);
            }
            Ok(())
        }
        MilestoneSubcommand::Edit {
            milestone,
            title,
            description,
            due_on,
            state,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let payload = forgejo::api::EditMilestoneOption {
                title,
                description,
                due_on,
                state,
            };
            let updated = client.edit_milestone(&owner, &repo, milestone, &payload)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&updated)?);
            } else {
                println!("Updated milestone #{}", updated.id);
            }
            Ok(())
        }
        MilestoneSubcommand::Delete {
            milestone,
            yes,
            repository,
            remote,
            host,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            if !yes
                && !confirm(&format!(
                    "Delete milestone {milestone}? Type yes to confirm:"
                ))?
            {
                bail!("milestone deletion was not confirmed");
            }
            client.delete_milestone(&owner, &repo, milestone)?;
            println!("Deleted milestone {milestone}");
            Ok(())
        }
    }
}

#[derive(Subcommand)]
pub enum CollaboratorSubcommand {
    List {
        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    View {
        collaborator: String,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Add {
        collaborator: String,

        #[arg(long)]
        permission: Option<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Permission {
        collaborator: String,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Remove {
        collaborator: String,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
pub struct CollaboratorCommand {
    #[command(subcommand)]
    pub command: CollaboratorSubcommand,
}

fn collaborator_path(owner: &str, repo: &str, collaborator: Option<&str>) -> String {
    match collaborator {
        Some(collaborator) => format!("/repos/{owner}/{repo}/collaborators/{collaborator}"),
        None => format!("/repos/{owner}/{repo}/collaborators"),
    }
}

pub fn collaborator(command: CollaboratorSubcommand) -> anyhow::Result<()> {
    match command {
        CollaboratorSubcommand::List {
            repository,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!(
                    "{}?{}",
                    collaborator_path(&owner, &repo, None),
                    page_query(page, limit)
                ),
                None,
            )?;
            print_json(&value, json)
        }
        CollaboratorSubcommand::View {
            collaborator,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &collaborator_path(&owner, &repo, Some(&collaborator)),
                None,
            )?;
            print_json(&value, json)
        }
        CollaboratorSubcommand::Add {
            collaborator,
            permission,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let body = permission.map(|permission| serde_json::json!({"permission": permission}));
            let value = json_request(
                &client,
                Method::Put,
                &collaborator_path(&owner, &repo, Some(&collaborator)),
                body.as_ref(),
            )?;
            print_json(&value, json)
        }
        CollaboratorSubcommand::Permission {
            collaborator,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!(
                    "{}/permission",
                    collaborator_path(&owner, &repo, Some(&collaborator))
                ),
                None,
            )?;
            print_json(&value, json)
        }
        CollaboratorSubcommand::Remove {
            collaborator,
            yes,
            repository,
            remote,
            host,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            if !yes
                && !confirm(&format!(
                    "Remove collaborator {collaborator}? Type yes to confirm:"
                ))?
            {
                bail!("collaborator removal was not confirmed");
            }
            client.api_request(
                Method::Delete,
                &collaborator_path(&owner, &repo, Some(&collaborator)),
                None,
            )?;
            println!("Removed collaborator {collaborator}");
            Ok(())
        }
    }
}

#[derive(Subcommand)]
pub enum TeamSubcommand {
    List {
        organization: String,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    View {
        organization: String,
        team_id: i64,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Create {
        organization: String,
        name: String,

        #[arg(long)]
        description: Option<String>,

        #[arg(long)]
        permission: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Edit {
        organization: String,
        team_id: i64,

        #[arg(long)]
        name: Option<String>,

        #[arg(long)]
        description: Option<String>,

        #[arg(long)]
        permission: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Delete {
        organization: String,
        team_id: i64,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
    MemberList {
        organization: String,
        team_id: i64,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    MemberAdd {
        organization: String,
        team_id: i64,
        username: String,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
    MemberRemove {
        organization: String,
        team_id: i64,
        username: String,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
    RepoList {
        organization: String,
        team_id: i64,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    RepoAdd {
        organization: String,
        team_id: i64,
        repository: String,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
    RepoRemove {
        organization: String,
        team_id: i64,
        repository: String,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
pub struct TeamCommand {
    #[command(subcommand)]
    pub command: TeamSubcommand,
}

fn team_path(organization: &str, team_id: i64, suffix: Option<&str>) -> String {
    match suffix {
        Some(suffix) => format!("/orgs/{organization}/teams/{team_id}/{suffix}"),
        None => format!("/orgs/{organization}/teams/{team_id}"),
    }
}

pub fn team(command: TeamSubcommand) -> anyhow::Result<()> {
    match command {
        TeamSubcommand::List {
            organization,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/orgs/{organization}/teams?{}", page_query(page, limit)),
                None,
            )?;
            print_json(&value, json)
        }
        TeamSubcommand::View {
            organization,
            team_id,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let value = json_request(
                &client,
                Method::Get,
                &team_path(&organization, team_id, None),
                None,
            )?;
            print_json(&value, json)
        }
        TeamSubcommand::Create {
            organization,
            name,
            description,
            permission,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let mut body = serde_json::json!({"name": name});
            if let Some(description) = description {
                body["description"] = Value::String(description);
            }
            if let Some(permission) = permission {
                body["permission"] = Value::String(permission);
            }
            let value = json_request(
                &client,
                Method::Post,
                &format!("/orgs/{organization}/teams"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
        TeamSubcommand::Edit {
            organization,
            team_id,
            name,
            description,
            permission,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let mut body = serde_json::Map::new();
            if let Some(name) = name {
                body.insert("name".into(), Value::String(name));
            }
            if let Some(description) = description {
                body.insert("description".into(), Value::String(description));
            }
            if let Some(permission) = permission {
                body.insert("permission".into(), Value::String(permission));
            }
            let value = json_request(
                &client,
                Method::Patch,
                &team_path(&organization, team_id, None),
                Some(&Value::Object(body)),
            )?;
            print_json(&value, json)
        }
        TeamSubcommand::Delete {
            organization,
            team_id,
            yes,
            remote,
            host,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            if !yes && !confirm(&format!("Delete team {team_id}? Type yes to confirm:"))? {
                bail!("team deletion was not confirmed");
            }
            client.api_request(
                Method::Delete,
                &team_path(&organization, team_id, None),
                None,
            )?;
            println!("Deleted team {team_id}");
            Ok(())
        }
        TeamSubcommand::MemberList {
            organization,
            team_id,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let value = json_request(
                &client,
                Method::Get,
                &format!(
                    "{}?{}",
                    team_path(&organization, team_id, Some("members")),
                    page_query(page, limit)
                ),
                None,
            )?;
            print_json(&value, json)
        }
        TeamSubcommand::MemberAdd {
            organization,
            team_id,
            username,
            remote,
            host,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            client.api_request(
                Method::Put,
                &team_path(&organization, team_id, Some(&format!("members/{username}"))),
                None,
            )?;
            println!("Added {username} to team {team_id}");
            Ok(())
        }
        TeamSubcommand::MemberRemove {
            organization,
            team_id,
            username,
            remote,
            host,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            client.api_request(
                Method::Delete,
                &team_path(&organization, team_id, Some(&format!("members/{username}"))),
                None,
            )?;
            println!("Removed {username} from team {team_id}");
            Ok(())
        }
        TeamSubcommand::RepoList {
            organization,
            team_id,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let value = json_request(
                &client,
                Method::Get,
                &format!(
                    "{}?{}",
                    team_path(&organization, team_id, Some("repos")),
                    page_query(page, limit)
                ),
                None,
            )?;
            print_json(&value, json)
        }
        TeamSubcommand::RepoAdd {
            organization,
            team_id,
            repository,
            remote,
            host,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            client.api_request(
                Method::Put,
                &team_path(&organization, team_id, Some(&format!("repos/{repository}"))),
                None,
            )?;
            println!("Added {repository} to team {team_id}");
            Ok(())
        }
        TeamSubcommand::RepoRemove {
            organization,
            team_id,
            repository,
            remote,
            host,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            client.api_request(
                Method::Delete,
                &team_path(&organization, team_id, Some(&format!("repos/{repository}"))),
                None,
            )?;
            println!("Removed {repository} from team {team_id}");
            Ok(())
        }
    }
}

#[derive(Subcommand)]
pub enum WebhookSubcommand {
    RepoList {
        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    RepoView {
        hook_id: i64,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    RepoCreate {
        url: String,

        #[arg(long)]
        events: Vec<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    RepoEdit {
        hook_id: i64,

        #[arg(long)]
        url: Option<String>,

        #[arg(long)]
        events: Vec<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    RepoDelete {
        hook_id: i64,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
    RepoTest {
        hook_id: i64,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
    OrgList {
        organization: String,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    OrgView {
        organization: String,
        hook_id: i64,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    OrgCreate {
        organization: String,
        url: String,

        #[arg(long)]
        events: Vec<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    OrgEdit {
        organization: String,
        hook_id: i64,

        #[arg(long)]
        url: Option<String>,

        #[arg(long)]
        events: Vec<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    OrgDelete {
        organization: String,
        hook_id: i64,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
pub struct WebhookCommand {
    #[command(subcommand)]
    pub command: WebhookSubcommand,
}

fn webhook_body(url: Option<String>, events: &[String]) -> Value {
    let mut body = serde_json::Map::new();
    if let Some(url) = url {
        body.insert(
            "config".into(),
            serde_json::json!({"content_type": "json", "url": url}),
        );
    }
    if !events.is_empty() {
        body.insert(
            "events".into(),
            Value::Array(events.iter().cloned().map(Value::String).collect()),
        );
    }
    Value::Object(body)
}

pub fn webhook(command: WebhookSubcommand) -> anyhow::Result<()> {
    match command {
        WebhookSubcommand::RepoList {
            repository,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/repos/{owner}/{repo}/hooks?{}", page_query(page, limit)),
                None,
            )?;
            print_json(&value, json)
        }
        WebhookSubcommand::RepoView {
            hook_id,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/repos/{owner}/{repo}/hooks/{hook_id}"),
                None,
            )?;
            print_json(&value, json)
        }
        WebhookSubcommand::RepoCreate {
            url,
            events,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let body = webhook_body(Some(url), &events);
            let value = json_request(
                &client,
                Method::Post,
                &format!("/repos/{owner}/{repo}/hooks"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
        WebhookSubcommand::RepoEdit {
            hook_id,
            url,
            events,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let body = webhook_body(url, &events);
            let value = json_request(
                &client,
                Method::Patch,
                &format!("/repos/{owner}/{repo}/hooks/{hook_id}"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
        WebhookSubcommand::RepoDelete {
            hook_id,
            yes,
            repository,
            remote,
            host,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            if !yes && !confirm(&format!("Delete webhook {hook_id}? Type yes to confirm:"))? {
                bail!("webhook deletion was not confirmed");
            }
            client.api_request(
                Method::Delete,
                &format!("/repos/{owner}/{repo}/hooks/{hook_id}"),
                None,
            )?;
            println!("Deleted webhook {hook_id}");
            Ok(())
        }
        WebhookSubcommand::RepoTest {
            hook_id,
            repository,
            remote,
            host,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            client.api_request(
                Method::Post,
                &format!("/repos/{owner}/{repo}/hooks/{hook_id}/test"),
                None,
            )?;
            println!("Triggered webhook {hook_id}");
            Ok(())
        }
        WebhookSubcommand::OrgList {
            organization,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/orgs/{organization}/hooks?{}", page_query(page, limit)),
                None,
            )?;
            print_json(&value, json)
        }
        WebhookSubcommand::OrgView {
            organization,
            hook_id,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/orgs/{organization}/hooks/{hook_id}"),
                None,
            )?;
            print_json(&value, json)
        }
        WebhookSubcommand::OrgCreate {
            organization,
            url,
            events,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let body = webhook_body(Some(url), &events);
            let value = json_request(
                &client,
                Method::Post,
                &format!("/orgs/{organization}/hooks"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
        WebhookSubcommand::OrgEdit {
            organization,
            hook_id,
            url,
            events,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let body = webhook_body(url, &events);
            let value = json_request(
                &client,
                Method::Patch,
                &format!("/orgs/{organization}/hooks/{hook_id}"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
        WebhookSubcommand::OrgDelete {
            organization,
            hook_id,
            yes,
            remote,
            host,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            if !yes && !confirm(&format!("Delete webhook {hook_id}? Type yes to confirm:"))? {
                bail!("webhook deletion was not confirmed");
            }
            client.api_request(
                Method::Delete,
                &format!("/orgs/{organization}/hooks/{hook_id}"),
                None,
            )?;
            println!("Deleted webhook {hook_id}");
            Ok(())
        }
    }
}

#[derive(Subcommand)]
pub enum ContentSubcommand {
    Create {
        path: String,

        #[arg(long)]
        file: Option<String>,
        message: String,

        #[arg(long)]
        branch: Option<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Update {
        path: String,

        #[arg(long)]
        file: Option<String>,
        message: String,

        #[arg(long)]
        branch: Option<String>,

        #[arg(long)]
        sha: Option<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Delete {
        path: String,
        message: String,

        #[arg(long)]
        branch: Option<String>,

        #[arg(long)]
        sha: Option<String>,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
}

#[derive(Args)]
pub struct ContentCommand {
    #[command(subcommand)]
    pub command: ContentSubcommand,
}

fn read_file_base64(file: Option<String>, stdin_when_missing: bool) -> anyhow::Result<String> {
    let bytes = match file {
        Some(file) if file != "-" => std::fs::read(file)?,
        _ if stdin_when_missing || file.as_deref() == Some("-") => {
            let mut bytes = Vec::new();
            std::io::stdin().read_to_end(&mut bytes)?;
            bytes
        }
        _ => bail!("provide a file path or pipe content to stdin"),
    };
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

pub fn content(command: ContentSubcommand) -> anyhow::Result<()> {
    match command {
        ContentSubcommand::Create {
            path,
            file,
            message,
            branch,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let encoded = read_file_base64(file, true)?;
            let mut body = serde_json::json!({"content": encoded, "message": message});
            if let Some(branch) = branch {
                body["branch"] = Value::String(branch);
            }
            let value = json_request(
                &client,
                Method::Post,
                &format!("/repos/{owner}/{repo}/contents/{path}"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
        ContentSubcommand::Update {
            path,
            file,
            message,
            branch,
            sha,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let encoded = read_file_base64(file, true)?;
            let mut body = serde_json::json!({"content": encoded, "message": message});
            if let Some(branch) = branch {
                body["branch"] = Value::String(branch);
            }
            if let Some(sha) = sha {
                body["sha"] = Value::String(sha);
            }
            let value = json_request(
                &client,
                Method::Put,
                &format!("/repos/{owner}/{repo}/contents/{path}"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
        ContentSubcommand::Delete {
            path,
            message,
            branch,
            sha,
            yes,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            if !yes && !confirm(&format!("Delete {path}? Type yes to confirm:"))? {
                bail!("file deletion was not confirmed");
            }
            let sha = match sha {
                Some(sha) => sha,
                None => {
                    let content = client.read_file(&owner, &repo, &path, branch.as_deref())?;
                    content.sha.context("the file did not report a SHA")?
                }
            };
            let mut body = serde_json::json!({"message": message, "sha": sha});
            if let Some(branch) = branch {
                body["branch"] = Value::String(branch);
            }
            let value = json_request(
                &client,
                Method::Delete,
                &format!("/repos/{owner}/{repo}/contents/{path}"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
    }
}

#[derive(Subcommand)]
pub enum ProjectSubcommand {
    RepoList {
        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    RepoView {
        project_id: i64,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    RepoCreate {
        title: String,

        #[arg(long)]
        description: Option<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    OrgList {
        organization: String,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    OrgView {
        organization: String,
        project_id: i64,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    OrgCreate {
        organization: String,
        title: String,

        #[arg(long)]
        description: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    UserList {
        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    UserView {
        project_id: i64,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    UserCreate {
        title: String,

        #[arg(long)]
        description: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Edit {
        project_id: i64,

        #[arg(long)]
        title: Option<String>,

        #[arg(long)]
        description: Option<String>,

        #[arg(long)]
        state: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Delete {
        project_id: i64,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
pub struct ProjectCommand {
    #[command(subcommand)]
    pub command: ProjectSubcommand,
}

pub fn project(command: ProjectSubcommand) -> anyhow::Result<()> {
    let list = |path: String,
                json: bool,
                page: u32,
                limit: u32,
                client: &ForgejoClient|
     -> anyhow::Result<()> {
        let value = json_request(
            client,
            Method::Get,
            &format!("{path}?{}", page_query(page, limit)),
            None,
        )?;
        print_json(&value, json)
    };
    match command {
        ProjectSubcommand::RepoList {
            repository,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            list(
                format!("/repos/{owner}/{repo}/projects"),
                json,
                page,
                limit,
                &client,
            )
        }
        ProjectSubcommand::RepoView {
            project_id,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/repos/{owner}/{repo}/projects/{project_id}"),
                None,
            )?;
            print_json(&value, json)
        }
        ProjectSubcommand::RepoCreate {
            title,
            description,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let mut body = serde_json::json!({"title": title});
            if let Some(description) = description {
                body["description"] = Value::String(description);
            }
            let value = json_request(
                &client,
                Method::Post,
                &format!("/repos/{owner}/{repo}/projects"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
        ProjectSubcommand::OrgList {
            organization,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            list(
                format!("/orgs/{organization}/projects"),
                json,
                page,
                limit,
                &client,
            )
        }
        ProjectSubcommand::OrgView {
            organization,
            project_id,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/orgs/{organization}/projects/{project_id}"),
                None,
            )?;
            print_json(&value, json)
        }
        ProjectSubcommand::OrgCreate {
            organization,
            title,
            description,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let mut body = serde_json::json!({"title": title});
            if let Some(description) = description {
                body["description"] = Value::String(description);
            }
            let value = json_request(
                &client,
                Method::Post,
                &format!("/orgs/{organization}/projects"),
                Some(&body),
            )?;
            print_json(&value, json)
        }
        ProjectSubcommand::UserList {
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            list("/user/projects".into(), json, page, limit, &client)
        }
        ProjectSubcommand::UserView {
            project_id,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/user/projects/{project_id}"),
                None,
            )?;
            print_json(&value, json)
        }
        ProjectSubcommand::UserCreate {
            title,
            description,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let mut body = serde_json::json!({"title": title});
            if let Some(description) = description {
                body["description"] = Value::String(description);
            }
            let value = json_request(&client, Method::Post, "/user/projects", Some(&body))?;
            print_json(&value, json)
        }
        ProjectSubcommand::Edit {
            project_id,
            title,
            description,
            state,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let mut body = serde_json::Map::new();
            if let Some(title) = title {
                body.insert("title".into(), Value::String(title));
            }
            if let Some(description) = description {
                body.insert("description".into(), Value::String(description));
            }
            if let Some(state) = state {
                body.insert("state".into(), Value::String(state));
            }
            let value = json_request(
                &client,
                Method::Patch,
                &format!("/projects/{project_id}"),
                Some(&Value::Object(body)),
            )?;
            print_json(&value, json)
        }
        ProjectSubcommand::Delete {
            project_id,
            yes,
            remote,
            host,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            if !yes
                && !confirm(&format!(
                    "Delete project {project_id}? Type yes to confirm:"
                ))?
            {
                bail!("project deletion was not confirmed");
            }
            client.api_request(Method::Delete, &format!("/projects/{project_id}"), None)?;
            println!("Deleted project {project_id}");
            Ok(())
        }
    }
}

#[derive(Subcommand)]
pub enum PackageSubcommand {
    List {
        owner: String,

        #[arg(long)]
        package_type: Option<String>,

        #[arg(long)]
        name: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    View {
        owner: String,
        package_type: String,
        name: String,
        version: String,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Delete {
        owner: String,
        package_type: String,
        name: String,
        version: String,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
pub struct PackageCommand {
    #[command(subcommand)]
    pub command: PackageSubcommand,
}

pub fn package(command: PackageSubcommand) -> anyhow::Result<()> {
    match command {
        PackageSubcommand::List {
            owner,
            package_type,
            name,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let mut query = page_query(page, limit);
            if let Some(package_type) = package_type {
                query.push_str(&format!("&type={package_type}"));
            }
            if let Some(name) = name {
                query.push_str(&format!("&name={name}"));
            }
            let value = json_request(
                &client,
                Method::Get,
                &format!("/packages/{owner}?{query}"),
                None,
            )?;
            print_json(&value, json)
        }
        PackageSubcommand::View {
            owner,
            package_type,
            name,
            version,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/packages/{owner}/{package_type}/{name}/{version}"),
                None,
            )?;
            print_json(&value, json)
        }
        PackageSubcommand::Delete {
            owner,
            package_type,
            name,
            version,
            yes,
            remote,
            host,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            if !yes
                && !confirm(&format!(
                    "Delete package {package_type}/{name}/{version}? Type yes to confirm:"
                ))?
            {
                bail!("package deletion was not confirmed");
            }
            client.api_request(
                Method::Delete,
                &format!("/packages/{owner}/{package_type}/{name}/{version}"),
                None,
            )?;
            println!("Deleted package {package_type}/{name}/{version}");
            Ok(())
        }
    }
}

#[derive(Subcommand)]
pub enum RunnerSubcommand {
    RepoList {
        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    RepoView {
        runner_id: i64,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    RepoDelete {
        runner_id: i64,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
    RepoToken {
        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    OrgList {
        organization: String,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    OrgView {
        organization: String,
        runner_id: i64,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    OrgDelete {
        organization: String,
        runner_id: i64,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
    OrgToken {
        organization: String,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
}

#[derive(Args)]
pub struct RunnerCommand {
    #[command(subcommand)]
    pub command: RunnerSubcommand,
}

pub fn runner(command: RunnerSubcommand) -> anyhow::Result<()> {
    match command {
        RunnerSubcommand::RepoList {
            repository,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!(
                    "/repos/{owner}/{repo}/actions/runners?{}",
                    page_query(page, limit)
                ),
                None,
            )?;
            print_json(&value, json)
        }
        RunnerSubcommand::RepoView {
            runner_id,
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/repos/{owner}/{repo}/actions/runners/{runner_id}"),
                None,
            )?;
            print_json(&value, json)
        }
        RunnerSubcommand::RepoDelete {
            runner_id,
            yes,
            repository,
            remote,
            host,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            if !yes && !confirm(&format!("Delete runner {runner_id}? Type yes to confirm:"))? {
                bail!("runner deletion was not confirmed");
            }
            client.api_request(
                Method::Delete,
                &format!("/repos/{owner}/{repo}/actions/runners/{runner_id}"),
                None,
            )?;
            println!("Deleted runner {runner_id}");
            Ok(())
        }
        RunnerSubcommand::RepoToken {
            repository,
            remote,
            host,
            json,
        } => {
            let (client, owner, repo) = resolve_repo(repository, remote, host)?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/repos/{owner}/{repo}/actions/runners/registration-token"),
                None,
            )?;
            print_json(&value, json)
        }
        RunnerSubcommand::OrgList {
            organization,
            remote,
            host,
            json,
            page,
            limit,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let value = json_request(
                &client,
                Method::Get,
                &format!(
                    "/orgs/{organization}/actions/runners?{}",
                    page_query(page, limit)
                ),
                None,
            )?;
            print_json(&value, json)
        }
        RunnerSubcommand::OrgView {
            organization,
            runner_id,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/orgs/{organization}/actions/runners/{runner_id}"),
                None,
            )?;
            print_json(&value, json)
        }
        RunnerSubcommand::OrgDelete {
            organization,
            runner_id,
            yes,
            remote,
            host,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            if !yes && !confirm(&format!("Delete runner {runner_id}? Type yes to confirm:"))? {
                bail!("runner deletion was not confirmed");
            }
            client.api_request(
                Method::Delete,
                &format!("/orgs/{organization}/actions/runners/{runner_id}"),
                None,
            )?;
            println!("Deleted runner {runner_id}");
            Ok(())
        }
        RunnerSubcommand::OrgToken {
            organization,
            remote,
            host,
            json,
        } => {
            let client = create_client_without_context(host.as_deref(), remote.as_deref())?;
            let value = json_request(
                &client,
                Method::Get,
                &format!("/orgs/{organization}/actions/runners/registration-token"),
                None,
            )?;
            print_json(&value, json)
        }
    }
}

#[derive(Subcommand)]
pub enum CommentSubcommand {
    List {
        number: i64,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,

        #[arg(long, default_value = "1")]
        page: u32,

        #[arg(long, default_value = "30")]
        limit: u32,
    },
    View {
        number: i64,
        comment_id: i64,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Edit {
        comment_id: i64,

        #[arg(long)]
        body: Option<String>,

        #[arg(long)]
        body_file: Option<String>,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    Delete {
        comment_id: i64,

        #[arg(long)]
        yes: bool,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Args)]
pub struct CommentCommand {
    #[command(subcommand)]
    pub command: CommentSubcommand,
}

pub fn comment(command: CommentSubcommand) -> anyhow::Result<()> {
    match command {
        CommentSubcommand::List {
            number,
            repository,
            remote,
            host,
            json,
            page,
            limit,
        } => issue_comment_list(repository, number, remote, host, json, page, limit),
        CommentSubcommand::View {
            number,
            comment_id,
            repository,
            remote,
            host,
            json,
        } => issue_comment_view(repository, number, comment_id, remote, host, json),
        CommentSubcommand::Edit {
            comment_id,
            body,
            body_file,
            repository,
            remote,
            host,
            json,
        } => issue_comment_edit(repository, comment_id, body, body_file, remote, host, json),
        CommentSubcommand::Delete {
            comment_id,
            yes,
            repository,
            remote,
            host,
        } => issue_comment_delete(repository, comment_id, yes, remote, host),
    }
}

#[derive(Subcommand)]
pub enum PullReviewSubcommand {
    List {
        number: i64,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
    View {
        number: i64,
        review_id: i64,

        #[arg(long)]
        repository: Option<String>,

        #[arg(long)]
        remote: Option<String>,

        #[arg(long)]
        host: Option<String>,

        #[arg(long)]
        json: bool,
    },
}

#[derive(Args)]
pub struct PullReviewCommand {
    #[command(subcommand)]
    pub command: PullReviewSubcommand,
}

pub fn pull_review(command: PullReviewSubcommand) -> anyhow::Result<()> {
    match command {
        PullReviewSubcommand::List {
            number,
            repository,
            remote,
            host,
            json,
        } => pull_review_list(repository, number, remote, host, json),
        PullReviewSubcommand::View {
            number,
            review_id,
            repository,
            remote,
            host,
            json,
        } => pull_review_view(repository, number, review_id, remote, host, json),
    }
}

#[derive(Args)]
pub struct ReleaseAssetRenameCommand {
    /// Release tag.
    pub tag: String,
    /// Asset name or ID.
    pub asset: String,
    /// New asset name.
    pub new_name: String,
    #[arg(short = 'R', long = "repo")]
    pub repository: Option<String>,
    #[arg(long)]
    pub remote: Option<String>,
    #[arg(long)]
    pub host: Option<String>,
    #[arg(long)]
    pub json: bool,
}
