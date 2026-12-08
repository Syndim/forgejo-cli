use std::{fmt, sync::Arc};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;
use url::Url;

use crate::VERSION;
use crate::auth::ResolvedAuth;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ApiRequest {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

impl fmt::Debug for ApiRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field(
                "headers",
                &self
                    .headers
                    .iter()
                    .map(|(name, value)| {
                        if name.eq_ignore_ascii_case("authorization") {
                            (name.clone(), "***".to_string())
                        } else {
                            (name.clone(), value.clone())
                        }
                    })
                    .collect::<Vec<_>>(),
            )
            .field("body", &self.body)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub bytes: Vec<u8>,
}

impl ApiResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header_name, _)| header_name.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json<T: DeserializeOwned>(&self) -> Result<T, ApiError> {
        let body = if self.body.trim().is_empty() {
            "null"
        } else {
            &self.body
        };

        serde_json::from_str(body).map_err(ApiError::from)
    }
}

pub trait HttpTransport: Send + Sync {
    fn send(&self, request: ApiRequest) -> Result<ApiResponse, ApiError>;

    fn send_multipart(
        &self,
        request: ApiRequest,
        file_path: &std::path::Path,
    ) -> Result<ApiResponse, ApiError>;
}

#[derive(Debug)]
pub struct ReqwestTransport {
    client: reqwest::blocking::Client,
}

impl ReqwestTransport {
    pub fn new() -> Result<Self, ApiError> {
        let client = reqwest::blocking::Client::builder()
            .build()
            .map_err(|error| ApiError::Transport(error.to_string()))?;
        Ok(Self { client })
    }
}

impl Default for ReqwestTransport {
    fn default() -> Self {
        Self::new().expect("failed to initialize the HTTP client")
    }
}

impl HttpTransport for ReqwestTransport {
    fn send(&self, request: ApiRequest) -> Result<ApiResponse, ApiError> {
        let method = reqwest::Method::from_bytes(request.method.as_str().as_bytes())
            .map_err(|error| ApiError::Transport(error.to_string()))?;
        let mut request_builder = self
            .client
            .request(method, &request.url)
            .header("User-Agent", format!("forgejo-cli/{VERSION}"))
            .header("Accept", "application/json");

        for (name, value) in &request.headers {
            request_builder = request_builder.header(name.as_str(), value.as_str());
        }

        if let Some(body) = request.body {
            request_builder = request_builder.body(body);
        }

        let response = match request_builder.send() {
            Ok(response) => response,
            Err(error) => {
                if error.is_timeout() {
                    return Err(ApiError::Timeout(error.to_string()));
                }

                if error.is_connect() {
                    return Err(ApiError::Connect(error.to_string()));
                }

                return Err(ApiError::Transport(error.to_string()));
            }
        };

        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let bytes = response
            .bytes()
            .map_err(|error| ApiError::Transport(error.to_string()))?;
        let body = String::from_utf8_lossy(&bytes).into_owned();

        Ok(ApiResponse {
            status,
            headers,
            body,
            bytes: bytes.to_vec(),
        })
    }

    fn send_multipart(
        &self,
        request: ApiRequest,
        file_path: &std::path::Path,
    ) -> Result<ApiResponse, ApiError> {
        let method = reqwest::Method::from_bytes(request.method.as_str().as_bytes())
            .map_err(|error| ApiError::Transport(error.to_string()))?;
        let mut request_builder = self
            .client
            .request(method, &request.url)
            .header("User-Agent", format!("forgejo-cli/{VERSION}"))
            .header("Accept", "application/json");

        for (name, value) in &request.headers {
            request_builder = request_builder.header(name.as_str(), value.as_str());
        }

        let part = reqwest::blocking::multipart::Part::file(file_path)
            .map_err(|error| ApiError::Transport(error.to_string()))?;
        let form = reqwest::blocking::multipart::Form::new().part("attachment", part);
        let response = request_builder
            .multipart(form)
            .send()
            .map_err(|error| ApiError::Transport(error.to_string()))?;

        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let bytes = response
            .bytes()
            .map_err(|error| ApiError::Transport(error.to_string()))?;
        let body = String::from_utf8_lossy(&bytes).into_owned();

        Ok(ApiResponse {
            status,
            headers,
            body,
            bytes: bytes.to_vec(),
        })
    }
}

#[derive(Debug, Error)]
pub enum ApiError {
    #[error("invalid API URL: {0}")]
    InvalidUrl(String),
    #[error("connection error: {0}")]
    Connect(String),
    #[error("request timed out: {0}")]
    Timeout(String),
    #[error("network error: {0}")]
    Transport(String),
    #[error("authentication failed")]
    Unauthorized,
    #[error("permission denied")]
    Forbidden,
    #[error("resource not found")]
    NotFound,
    #[error("rate limit exceeded")]
    RateLimited { retry_after: Option<u64> },
    #[error("invalid request: {0}")]
    Validation(String),
    #[error("API returned status {status}: {message}")]
    Status { status: u16, message: String },
    #[error("failed to encode request body")]
    Encode(#[from] serde_json::Error),
}

fn forgejo_error_message(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("message")
                .and_then(|message| message.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| body.trim().to_string())
}

fn error_from_response(response: &ApiResponse) -> ApiError {
    let status = response.status;
    let message = forgejo_error_message(&response.body);

    match status {
        401 => ApiError::Unauthorized,
        403 => ApiError::Forbidden,
        404 => ApiError::NotFound,
        429 => ApiError::RateLimited {
            retry_after: response
                .header("Retry-After")
                .and_then(|value| value.trim().parse().ok()),
        },
        400 | 422 => ApiError::Validation(message),
        _ => ApiError::Status { status, message },
    }
}

#[derive(Clone)]
pub struct ForgejoClient {
    base_url: String,
    token: crate::auth::SecretToken,
    transport: Arc<dyn HttpTransport>,
}

impl fmt::Debug for ForgejoClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForgejoClient")
            .field("base_url", &self.base_url)
            .field("token", &"***")
            .finish()
    }
}

impl ForgejoClient {
    pub fn new(auth: ResolvedAuth) -> Result<Self, ApiError> {
        let transport = Arc::new(ReqwestTransport::new()?);
        Ok(Self::with_transport(auth, transport))
    }

    pub fn with_transport(auth: ResolvedAuth, transport: Arc<dyn HttpTransport>) -> Self {
        Self {
            base_url: auth.host.trim_end_matches('/').to_string(),
            token: auth.token,
            transport,
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn build_url(&self, path: &str) -> Result<String, ApiError> {
        if !path.starts_with('/') {
            return Err(ApiError::InvalidUrl(path.to_string()));
        }

        let url = format!("{}/api/v1{}", self.base_url.trim_end_matches('/'), path);
        Url::parse(&url).map_err(|_| ApiError::InvalidUrl(url.clone()))?;
        Ok(url)
    }

    fn send_request_with_headers(
        &self,
        method: Method,
        path: &str,
        extra_headers: &[(String, String)],
        body: Option<String>,
    ) -> Result<ApiResponse, ApiError> {
        let url = self.build_url(path)?;
        let mut headers = vec![
            ("Accept".to_string(), "application/json".to_string()),
            (
                "Authorization".to_string(),
                format!("token {}", self.token.as_str()),
            ),
        ];

        if body.is_some() {
            headers.push(("Content-Type".to_string(), "application/json".to_string()));
        }

        headers.extend(extra_headers.iter().cloned());

        self.transport.send(ApiRequest {
            method,
            url,
            headers,
            body,
        })
    }

    pub fn request<T>(
        &self,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
    ) -> Result<T, ApiError>
    where
        T: DeserializeOwned,
    {
        let body = body
            .map(serde_json::to_string)
            .transpose()?
            .filter(|body| !body.trim().is_empty());
        let response = self.send_request_with_headers(method, path, &[], body)?;

        if !response.is_success() {
            return Err(error_from_response(&response));
        }

        response.json()
    }

    pub fn get_json<T>(&self, path: &str) -> Result<T, ApiError>
    where
        T: DeserializeOwned,
    {
        self.request(Method::Get, path, None::<&serde_json::Value>)
    }

    pub fn get_page<T>(&self, path: &str, page: u32, per_page: u32) -> Result<Vec<T>, ApiError>
    where
        T: DeserializeOwned,
    {
        if page == 0 {
            return Err(ApiError::InvalidUrl(path.to_string()));
        }

        if per_page == 0 {
            return Err(ApiError::InvalidUrl(path.to_string()));
        }

        let separator = if path.contains('?') { '&' } else { '?' };
        self.request(
            Method::Get,
            &format!("{path}{separator}page={page}&limit={per_page}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn get_all_pages<T>(&self, path: &str, per_page: u32) -> Result<Vec<T>, ApiError>
    where
        T: DeserializeOwned,
    {
        let mut results = Vec::new();
        let mut page = 1;

        loop {
            let items: Vec<T> = self.get_page(path, page, per_page)?;
            if items.is_empty() {
                break;
            }

            results.extend(items);
            page += 1;
        }

        Ok(results)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub login: Option<String>,
    pub full_name: Option<String>,
    pub avatar_url: Option<String>,
    pub html_url: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub visibility: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Repository {
    pub id: i64,
    pub owner: User,
    pub name: String,
    pub full_name: String,
    pub private: Option<bool>,
    pub fork: Option<bool>,
    pub archived: Option<bool>,
    pub description: Option<String>,
    pub default_branch: Option<String>,
    pub html_url: String,
    pub clone_url: Option<String>,
    pub ssh_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Label {
    pub id: i64,
    pub name: String,
    pub color: String,
    pub description: Option<String>,
    #[serde(default)]
    pub exclusive: Option<bool>,
    #[serde(default)]
    pub is_archived: Option<bool>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateLabelOption {
    pub name: String,
    pub color: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclusive: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_archived: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct EditLabelOption {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclusive: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_archived: Option<bool>,
}

pub fn normalize_label_color(color: &str) -> Result<String, ApiError> {
    let color = color.trim().trim_start_matches('#');
    if color.is_empty() {
        return Err(ApiError::Validation(
            "a label color is required".to_string(),
        ));
    }

    let color = if color.len() == 3 {
        color
            .chars()
            .flat_map(|character| [character, character])
            .collect::<String>()
    } else {
        color.to_string()
    };

    if color.len() != 6
        || color
            .chars()
            .any(|character| !character.is_ascii_hexdigit())
    {
        return Err(ApiError::Validation(format!(
            "invalid label color: {color}"
        )));
    }

    Ok(format!("#{color}"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Milestone {
    pub id: i64,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub due_on: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub open_issues: Option<i64>,
    #[serde(default)]
    pub closed_issues: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateMilestoneOption {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_on: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EditMilestoneOption {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_on: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issue {
    pub id: i64,
    pub number: i64,
    pub title: String,
    pub state: String,
    pub body: Option<String>,
    pub user: Option<User>,
    pub assignees: Option<Vec<User>>,
    pub labels: Option<Vec<Label>>,
    pub milestone: Option<Milestone>,
    pub html_url: String,
    pub url: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub is_locked: Option<bool>,
    #[serde(default)]
    pub pin_order: Option<i64>,
    #[serde(default)]
    pub pull_request: Option<serde_json::Value>,
    #[serde(default)]
    pub repository: Option<Repository>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Comment {
    pub id: i64,
    pub body: String,
    pub user: Option<User>,
    pub html_url: Option<String>,
    pub issue_url: Option<String>,
    pub pull_request_url: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IssueFilters {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue_type: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub milestones: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assigned_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mentioned_by: Option<String>,
}

impl IssueFilters {
    pub fn to_query(&self) -> String {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        if let Some(value) = self
            .state
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            query.append_pair("state", value);
        }
        if !self.labels.is_empty() {
            query.append_pair("labels", &self.labels.join(","));
        }
        if let Some(value) = self
            .search
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            query.append_pair("q", value);
        }
        if let Some(value) = self
            .issue_type
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            query.append_pair("type", value);
        }
        if !self.milestones.is_empty() {
            query.append_pair("milestones", &self.milestones.join(","));
        }
        for (name, value) in [
            ("since", self.since.as_deref()),
            ("before", self.before.as_deref()),
            ("created_by", self.created_by.as_deref()),
            ("assigned_by", self.assigned_by.as_deref()),
            ("mentioned_by", self.mentioned_by.as_deref()),
        ] {
            if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
                query.append_pair(name, value);
            }
        }

        query.finish()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateIssueOption {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignees: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestone: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed: Option<bool>,
}

impl CreateIssueOption {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: None,
            assignees: None,
            labels: None,
            milestone: None,
            closed: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct EditIssueOption {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignees: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestone: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateIssueCommentOption {
    pub body: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SetIssueLabelsOption {
    pub labels: Vec<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullRequestBranchInfo {
    pub label: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub sha: String,
    pub repo_id: i64,
    #[serde(default)]
    pub repo: Option<Repository>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullRequest {
    pub id: i64,
    pub number: i64,
    pub title: String,
    pub state: String,
    pub body: Option<String>,
    pub user: Option<User>,
    pub html_url: String,
    pub url: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    #[serde(default)]
    pub merged_at: Option<String>,
    #[serde(default)]
    pub merged: Option<bool>,
    #[serde(default)]
    pub draft: Option<bool>,
    #[serde(default)]
    pub mergeable: Option<bool>,
    #[serde(default)]
    pub merge_commit_sha: Option<String>,
    #[serde(default)]
    pub merge_base: Option<String>,
    #[serde(default)]
    pub base: Option<PullRequestBranchInfo>,
    #[serde(default)]
    pub head: Option<PullRequestBranchInfo>,
    #[serde(default)]
    pub merged_by: Option<User>,
    #[serde(default)]
    pub assignees: Option<Vec<User>>,
    #[serde(default)]
    pub requested_reviewers: Option<Vec<User>>,
    #[serde(default)]
    pub labels: Option<Vec<Label>>,
    #[serde(default)]
    pub milestone: Option<Milestone>,
    #[serde(default)]
    pub diff_url: Option<String>,
    #[serde(default)]
    pub patch_url: Option<String>,
    #[serde(default)]
    pub comments: Option<i64>,
    #[serde(default)]
    pub review_comments: Option<i64>,
    #[serde(default)]
    pub additions: Option<i64>,
    #[serde(default)]
    pub deletions: Option<i64>,
    #[serde(default)]
    pub changed_files: Option<i64>,
    #[serde(default)]
    pub allow_maintainer_edit: Option<bool>,
    #[serde(default)]
    pub is_locked: Option<bool>,
    #[serde(default)]
    pub pin_order: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatePullRequestOption {
    pub title: String,
    pub base: String,
    pub head: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignees: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestone: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
}

impl CreatePullRequestOption {
    pub fn new(title: impl Into<String>, base: impl Into<String>, head: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            base: base.into(),
            head: head.into(),
            body: None,
            assignees: None,
            labels: None,
            milestone: None,
            due_date: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct EditPullRequestOption {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignees: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestone: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_maintainer_edit: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MergePullRequestOption {
    #[serde(rename = "Do")]
    pub do_method: String,
    #[serde(rename = "MergeMessageField", skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(rename = "MergeTitleField", skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(rename = "MergeCommitID", skip_serializing_if = "Option::is_none")]
    pub merge_commit_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_commit_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delete_branch_after_merge: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub force_merge: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_when_checks_succeed: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatePullReviewOption {
    pub event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comments: Option<Vec<CreatePullReviewCommentOption>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatePullReviewCommentOption {
    pub body: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_position: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_position: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_lines_count: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PullRequestFilters {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestone: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
}

impl PullRequestFilters {
    pub fn to_query(&self) -> String {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        if let Some(value) = self
            .state
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            query.append_pair("state", value);
        }
        if let Some(value) = self
            .sort
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            query.append_pair("sort", value);
        }
        if let Some(value) = self.milestone {
            query.append_pair("milestone", &value.to_string());
        }
        if !self.labels.is_empty() {
            query.append_pair(
                "labels",
                &self
                    .labels
                    .iter()
                    .map(|label| label.to_string())
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
        for (name, value) in [
            ("poster", self.poster.as_deref()),
            ("base", self.base.as_deref()),
            ("head", self.head.as_deref()),
        ] {
            if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
                query.append_pair(name, value);
            }
        }

        query.finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullReview {
    pub id: i64,
    pub state: String,
    pub body: Option<String>,
    pub user: Option<User>,
    pub commit_id: Option<String>,
    pub html_url: Option<String>,
    pub pull_request_url: Option<String>,
    pub submitted_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub official: Option<bool>,
    #[serde(default)]
    pub stale: Option<bool>,
    #[serde(default)]
    pub dismissed: Option<bool>,
    #[serde(default)]
    pub comments_count: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attachment {
    pub id: i64,
    pub name: String,
    pub size: Option<i64>,
    pub browser_download_url: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub download_count: Option<i64>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub uuid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    pub id: i64,
    pub tag_name: String,
    pub name: Option<String>,
    pub body: Option<String>,
    pub draft: Option<bool>,
    pub prerelease: Option<bool>,
    pub created_at: String,
    pub published_at: Option<String>,
    pub assets: Option<Vec<Attachment>>,
    pub html_url: Option<String>,
    #[serde(default)]
    pub author: Option<User>,
    #[serde(default)]
    pub target_commitish: Option<String>,
    #[serde(default)]
    pub upload_url: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub tarball_url: Option<String>,
    #[serde(default)]
    pub zipball_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CreateReleaseOption {
    pub tag_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prerelease: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_commitish: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct EditReleaseOption {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prerelease: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_commitish: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct EditAttachmentOption {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRepoOption {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_init: Option<bool>,
}

impl CreateRepoOption {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            private: None,
            default_branch: None,
            auto_init: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EditRepoOption {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_issues: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_projects: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_releases: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_wiki: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_actions: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateForkOption {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
}

impl ForgejoClient {
    pub fn list_gitignore_templates(&self) -> Result<Vec<String>, ApiError> {
        self.get_json("/gitignore/templates")
    }

    pub fn get_gitignore_template(&self, name: &str) -> Result<GitignoreTemplateInfo, ApiError> {
        self.get_json(&format!("/gitignore/templates/{name}"))
    }

    pub fn list_license_templates(&self) -> Result<Vec<LicenseTemplate>, ApiError> {
        self.get_json("/licenses")
    }

    pub fn get_license_template(&self, name: &str) -> Result<LicenseTemplateInfo, ApiError> {
        self.get_json(&format!("/licenses/{name}"))
    }

    pub fn list_deploy_keys(
        &self,
        owner: &str,
        repo: &str,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<DeployKey>, ApiError> {
        self.get_page(&format!("/repos/{owner}/{repo}/keys"), page, per_page)
    }

    pub fn add_deploy_key(
        &self,
        owner: &str,
        repo: &str,
        payload: &CreateKeyOption,
    ) -> Result<DeployKey, ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/keys"),
            Some(payload),
        )
    }

    pub fn delete_deploy_key(&self, owner: &str, repo: &str, id: i64) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}/keys/{id}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn get_repository(&self, owner: &str, repo: &str) -> Result<Repository, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}"))
    }

    pub fn list_authenticated_repositories(
        &self,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<Repository>, ApiError> {
        self.get_page("/user/repos", page, per_page)
    }

    pub fn list_user_repositories(
        &self,
        owner: &str,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<Repository>, ApiError> {
        self.get_page(&format!("/users/{owner}/repos"), page, per_page)
    }

    pub fn list_org_repositories(
        &self,
        owner: &str,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<Repository>, ApiError> {
        self.get_page(&format!("/orgs/{owner}/repos"), page, per_page)
    }

    pub fn list_repositories(
        &self,
        owner: Option<&str>,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<Repository>, ApiError> {
        match owner {
            None => self.list_authenticated_repositories(page, per_page),
            Some(owner) => match self.list_user_repositories(owner, page, per_page) {
                Err(ApiError::NotFound) => self.list_org_repositories(owner, page, per_page),
                result => result,
            },
        }
    }

    pub fn create_repository(
        &self,
        owner: Option<&str>,
        payload: &CreateRepoOption,
    ) -> Result<Repository, ApiError> {
        match owner {
            Some(owner) => {
                self.request(Method::Post, &format!("/orgs/{owner}/repos"), Some(payload))
            }
            None => self.request(Method::Post, "/user/repos", Some(payload)),
        }
    }

    pub fn fork_repository(
        &self,
        owner: &str,
        repo: &str,
        payload: Option<&CreateForkOption>,
    ) -> Result<Repository, ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/forks"),
            payload,
        )
    }

    pub fn edit_repository(
        &self,
        owner: &str,
        repo: &str,
        payload: &EditRepoOption,
    ) -> Result<Repository, ApiError> {
        self.request(
            Method::Patch,
            &format!("/repos/{owner}/{repo}"),
            Some(payload),
        )
    }

    pub fn mirror_sync_repository(&self, owner: &str, repo: &str) -> Result<(), ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/mirror-sync"),
            None::<&serde_json::Value>,
        )
    }

    pub fn sync_fork_repository(&self, owner: &str, repo: &str) -> Result<(), ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/sync_fork"),
            None::<&serde_json::Value>,
        )
    }

    pub fn read_file(
        &self,
        owner: &str,
        repo: &str,
        path: &str,
        reference: Option<&str>,
    ) -> Result<Content, ApiError> {
        let reference = reference.filter(|value| !value.trim().is_empty());
        let query = reference
            .map(|value| {
                format!(
                    "?ref={}",
                    url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>()
                )
            })
            .unwrap_or_default();
        self.get_json(&format!("/repos/{owner}/{repo}/contents/{path}{query}"))
    }

    pub fn read_directory(
        &self,
        owner: &str,
        repo: &str,
        path: &str,
        reference: Option<&str>,
    ) -> Result<Vec<Content>, ApiError> {
        let reference = reference.filter(|value| !value.trim().is_empty());
        let query = reference
            .map(|value| {
                format!(
                    "?ref={}",
                    url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>()
                )
            })
            .unwrap_or_default();
        self.get_json(&format!("/repos/{owner}/{repo}/contents/{path}{query}"))
    }

    pub fn delete_repository(&self, owner: &str, repo: &str) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}"),
            None::<&serde_json::Value>,
        )
    }
}

impl ForgejoClient {
    pub fn list_issues(
        &self,
        owner: &str,
        repo: &str,
        filters: &IssueFilters,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<Issue>, ApiError> {
        let query = filters.to_query();
        let path = if query.is_empty() {
            format!("/repos/{owner}/{repo}/issues")
        } else {
            format!("/repos/{owner}/{repo}/issues?{query}")
        };
        self.get_page(&path, page, per_page)
    }

    pub fn get_issue(&self, owner: &str, repo: &str, index: i64) -> Result<Issue, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}/issues/{index}"))
    }

    pub fn create_issue(
        &self,
        owner: &str,
        repo: &str,
        payload: &CreateIssueOption,
    ) -> Result<Issue, ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/issues"),
            Some(payload),
        )
    }

    pub fn delete_issue(&self, owner: &str, repo: &str, index: i64) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}/issues/{index}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn lock_issue(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
        reason: Option<&str>,
    ) -> Result<(), ApiError> {
        let payload = reason.map(|reason| serde_json::json!({ "reason": reason }));
        self.request(
            Method::Put,
            &format!("/repos/{owner}/{repo}/issues/{index}/lock"),
            payload.as_ref(),
        )
    }

    pub fn unlock_issue(&self, owner: &str, repo: &str, index: i64) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}/issues/{index}/lock"),
            None::<&serde_json::Value>,
        )
    }

    pub fn pin_issue(&self, owner: &str, repo: &str, index: i64) -> Result<(), ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/issues/{index}/pin"),
            None::<&serde_json::Value>,
        )
    }

    pub fn unpin_issue(&self, owner: &str, repo: &str, index: i64) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}/issues/{index}/pin"),
            None::<&serde_json::Value>,
        )
    }

    pub fn edit_issue(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
        payload: &EditIssueOption,
    ) -> Result<Issue, ApiError> {
        self.request(
            Method::Patch,
            &format!("/repos/{owner}/{repo}/issues/{index}"),
            Some(payload),
        )
    }

    pub fn create_issue_comment(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
        payload: &CreateIssueCommentOption,
    ) -> Result<Comment, ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/issues/{index}/comments"),
            Some(payload),
        )
    }

    pub fn set_issue_labels(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
        payload: &SetIssueLabelsOption,
    ) -> Result<Issue, ApiError> {
        self.request(
            Method::Put,
            &format!("/repos/{owner}/{repo}/issues/{index}/labels"),
            Some(payload),
        )
    }

    pub fn list_issue_comments(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<Comment>, ApiError> {
        self.get_page(
            &format!("/repos/{owner}/{repo}/issues/{index}/comments"),
            page,
            per_page,
        )
    }

    pub fn get_issue_comment(
        &self,
        owner: &str,
        repo: &str,
        comment_id: i64,
    ) -> Result<Comment, ApiError> {
        self.get_json(&format!(
            "/repos/{owner}/{repo}/issues/comments/{comment_id}"
        ))
    }

    pub fn edit_issue_comment(
        &self,
        owner: &str,
        repo: &str,
        comment_id: i64,
        body: &str,
    ) -> Result<Comment, ApiError> {
        self.request(
            Method::Patch,
            &format!("/repos/{owner}/{repo}/issues/comments/{comment_id}"),
            Some(&serde_json::json!({ "body": body })),
        )
    }

    pub fn delete_issue_comment(
        &self,
        owner: &str,
        repo: &str,
        comment_id: i64,
    ) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}/issues/comments/{comment_id}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn get_pull_review(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
        review_id: i64,
    ) -> Result<PullReview, ApiError> {
        self.get_json(&format!(
            "/repos/{owner}/{repo}/pulls/{index}/reviews/{review_id}"
        ))
    }

    pub fn list_milestones(
        &self,
        owner: &str,
        repo: &str,
        query: &str,
    ) -> Result<Vec<Milestone>, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}/milestones?{query}"))
    }

    pub fn create_milestone(
        &self,
        owner: &str,
        repo: &str,
        payload: &CreateMilestoneOption,
    ) -> Result<Milestone, ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/milestones"),
            Some(payload),
        )
    }

    pub fn edit_milestone(
        &self,
        owner: &str,
        repo: &str,
        milestone_id: i64,
        payload: &EditMilestoneOption,
    ) -> Result<Milestone, ApiError> {
        self.request(
            Method::Patch,
            &format!("/repos/{owner}/{repo}/milestones/{milestone_id}"),
            Some(payload),
        )
    }

    pub fn delete_milestone(
        &self,
        owner: &str,
        repo: &str,
        milestone_id: i64,
    ) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}/milestones/{milestone_id}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn list_repository_labels(
        &self,
        owner: &str,
        repo: &str,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<Label>, ApiError> {
        self.get_page(&format!("/repos/{owner}/{repo}/labels"), page, per_page)
    }
}

impl ForgejoClient {
    pub fn list_pull_requests(
        &self,
        owner: &str,
        repo: &str,
        filters: &PullRequestFilters,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<PullRequest>, ApiError> {
        let query = filters.to_query();
        let path = if query.is_empty() {
            format!("/repos/{owner}/{repo}/pulls")
        } else {
            format!("/repos/{owner}/{repo}/pulls?{query}")
        };
        self.get_page(&path, page, per_page)
    }

    pub fn get_pull_request(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
    ) -> Result<PullRequest, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}/pulls/{index}"))
    }

    pub fn create_pull_request(
        &self,
        owner: &str,
        repo: &str,
        payload: &CreatePullRequestOption,
    ) -> Result<PullRequest, ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/pulls"),
            Some(payload),
        )
    }

    pub fn edit_pull_request(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
        payload: &EditPullRequestOption,
    ) -> Result<PullRequest, ApiError> {
        self.request(
            Method::Patch,
            &format!("/repos/{owner}/{repo}/pulls/{index}"),
            Some(payload),
        )
    }

    pub fn get_pull_request_diff(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
        patch: bool,
        binary: bool,
    ) -> Result<Vec<u8>, ApiError> {
        let diff_type = if patch { "patch" } else { "diff" };
        let query = if binary { "?binary=true" } else { "" };
        let response = self.transport.send(ApiRequest {
            method: Method::Get,
            url: format!(
                "{}/api/v1/repos/{owner}/{repo}/pulls/{index}.{diff_type}{query}",
                self.base_url.trim_end_matches('/')
            ),
            headers: vec![
                (
                    "Authorization".to_string(),
                    format!("token {}", self.token.as_str()),
                ),
                ("Accept".to_string(), "text/plain".to_string()),
            ],
            body: None,
        })?;

        if !response.is_success() {
            return Err(error_from_response(&response));
        }

        Ok(response.bytes)
    }

    pub fn get_combined_status(
        &self,
        owner: &str,
        repo: &str,
        reference: &str,
        page: u32,
        per_page: u32,
    ) -> Result<CombinedStatus, ApiError> {
        let encoded =
            url::form_urlencoded::byte_serialize(reference.as_bytes()).collect::<String>();
        self.get_json(&format!(
            "/repos/{owner}/{repo}/commits/{encoded}/status?page={page}&limit={per_page}"
        ))
    }

    pub fn update_pull_request_branch(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
        rebase: bool,
    ) -> Result<(), ApiError> {
        let style = if rebase { "rebase" } else { "merge" };
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/pulls/{index}/update?style={style}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn merge_pull_request(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
        payload: &MergePullRequestOption,
    ) -> Result<(), ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/pulls/{index}/merge"),
            Some(payload),
        )
    }

    pub fn create_pull_review(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
        payload: &CreatePullReviewOption,
    ) -> Result<PullReview, ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/pulls/{index}/reviews"),
            Some(payload),
        )
    }

    pub fn list_pull_reviews(
        &self,
        owner: &str,
        repo: &str,
        index: i64,
    ) -> Result<Vec<PullReview>, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}/pulls/{index}/reviews"))
    }
}

impl ForgejoClient {
    pub fn list_releases(
        &self,
        owner: &str,
        repo: &str,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<Release>, ApiError> {
        self.get_page(&format!("/repos/{owner}/{repo}/releases"), page, per_page)
    }

    pub fn get_release(&self, owner: &str, repo: &str, id: i64) -> Result<Release, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}/releases/{id}"))
    }

    pub fn get_latest_release(&self, owner: &str, repo: &str) -> Result<Release, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}/releases/latest"))
    }

    pub fn get_release_by_tag(
        &self,
        owner: &str,
        repo: &str,
        tag: &str,
    ) -> Result<Release, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}/releases/tags/{tag}"))
    }

    pub fn create_release(
        &self,
        owner: &str,
        repo: &str,
        payload: &CreateReleaseOption,
    ) -> Result<Release, ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/releases"),
            Some(payload),
        )
    }

    pub fn edit_release(
        &self,
        owner: &str,
        repo: &str,
        id: i64,
        payload: &EditReleaseOption,
    ) -> Result<Release, ApiError> {
        self.request(
            Method::Patch,
            &format!("/repos/{owner}/{repo}/releases/{id}"),
            Some(payload),
        )
    }

    pub fn delete_release(&self, owner: &str, repo: &str, id: i64) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}/releases/{id}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn list_release_assets(
        &self,
        owner: &str,
        repo: &str,
        release_id: i64,
    ) -> Result<Vec<Attachment>, ApiError> {
        self.get_json(&format!(
            "/repos/{owner}/{repo}/releases/{release_id}/assets"
        ))
    }

    pub fn upload_release_asset(
        &self,
        owner: &str,
        repo: &str,
        release_id: i64,
        file_path: &std::path::Path,
        file_name: &str,
    ) -> Result<Attachment, ApiError> {
        let url = format!(
            "{}/api/v1/repos/{owner}/{repo}/releases/{release_id}/assets?name={}",
            self.base_url.trim_end_matches('/'),
            url::form_urlencoded::byte_serialize(file_name.as_bytes()).collect::<String>()
        );
        let response = self.transport.send_multipart(
            ApiRequest {
                method: Method::Post,
                url,
                headers: vec![],
                body: None,
            },
            file_path,
        )?;

        if !response.is_success() {
            return Err(error_from_response(&response));
        }

        response.json()
    }

    pub fn delete_release_asset(
        &self,
        owner: &str,
        repo: &str,
        release_id: i64,
        attachment_id: i64,
    ) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}/releases/{release_id}/assets/{attachment_id}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn edit_release_asset(
        &self,
        owner: &str,
        repo: &str,
        release_id: i64,
        attachment_id: i64,
        payload: &EditAttachmentOption,
    ) -> Result<Attachment, ApiError> {
        self.request(
            Method::Patch,
            &format!("/repos/{owner}/{repo}/releases/{release_id}/assets/{attachment_id}"),
            Some(payload),
        )
    }

    pub fn download_release_asset(
        &self,
        attachment: &Attachment,
        destination: &std::path::Path,
    ) -> Result<(), ApiError> {
        let response = self.transport.send(ApiRequest {
            method: Method::Get,
            url: attachment.browser_download_url.clone(),
            headers: vec![
                (
                    "Authorization".to_string(),
                    format!("token {}", self.token.as_str()),
                ),
                ("Accept".to_string(), "application/octet-stream".to_string()),
            ],
            body: None,
        })?;

        if !response.is_success() {
            return Err(error_from_response(&response));
        }

        std::fs::write(destination, response.bytes)
            .map_err(|error| ApiError::Transport(error.to_string()))?;
        Ok(())
    }
}

impl ForgejoClient {
    pub fn get_label(&self, owner: &str, repo: &str, id: i64) -> Result<Label, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}/labels/{id}"))
    }

    pub fn create_label(
        &self,
        owner: &str,
        repo: &str,
        payload: &CreateLabelOption,
    ) -> Result<Label, ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/labels"),
            Some(payload),
        )
    }

    pub fn edit_label(
        &self,
        owner: &str,
        repo: &str,
        id: i64,
        payload: &EditLabelOption,
    ) -> Result<Label, ApiError> {
        self.request(
            Method::Patch,
            &format!("/repos/{owner}/{repo}/labels/{id}"),
            Some(payload),
        )
    }

    pub fn delete_label(&self, owner: &str, repo: &str, id: i64) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}/labels/{id}"),
            None::<&serde_json::Value>,
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionRunStep {
    pub name: String,
    pub number: i64,
    pub status: String,
    #[serde(default)]
    pub started: Option<String>,
    #[serde(default)]
    pub stopped: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionRunJob {
    pub id: i64,
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub run_id: Option<i64>,
    #[serde(default)]
    pub attempt: Option<i64>,
    #[serde(default)]
    pub task_id: Option<i64>,
    #[serde(default)]
    pub needs: Option<Vec<String>>,
    #[serde(default)]
    pub runs_on: Option<Vec<String>>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub steps: Option<Vec<ActionRunStep>>,
}

#[derive(Debug, Clone, Default)]
pub struct JobLogOptions {
    pub attempt: Option<i64>,
    pub step: Option<i64>,
    pub query: Option<String>,
    pub case_insensitive: bool,
    pub ndjson: bool,
}

impl JobLogOptions {
    fn to_query(&self) -> String {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        if let Some(value) = self.attempt {
            query.append_pair("attempt", &value.to_string());
        }
        if let Some(value) = self.step {
            query.append_pair("step", &value.to_string());
        }
        if let Some(value) = self
            .query
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            query.append_pair("q", value);
        }
        if self.case_insensitive
            && self
                .query
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        {
            query.append_pair("qi", "true");
        }
        if self.ndjson {
            query.append_pair("format", "ndjson");
        }

        query.finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionRunList {
    #[serde(default)]
    pub total_count: i64,
    #[serde(default)]
    pub workflow_runs: Vec<ActionRun>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionRun {
    pub id: i64,
    pub title: String,
    pub status: String,
    pub workflow_id: String,
    #[serde(default)]
    pub index_in_repo: Option<i64>,
    #[serde(default)]
    pub event: Option<String>,
    #[serde(default)]
    pub trigger_event: Option<String>,
    #[serde(default)]
    pub prettyref: Option<String>,
    #[serde(default)]
    pub commit_sha: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub created: Option<String>,
    #[serde(default)]
    pub started: Option<String>,
    #[serde(default)]
    pub stopped: Option<String>,
    #[serde(default)]
    pub updated: Option<String>,
    #[serde(default)]
    pub duration: Option<i64>,
    #[serde(default)]
    pub is_fork_pull_request: Option<bool>,
    #[serde(default)]
    pub need_approval: Option<bool>,
    #[serde(default)]
    pub is_ref_deleted: Option<bool>,
    #[serde(default)]
    pub trigger_user: Option<User>,
    #[serde(default)]
    pub repository: Option<Repository>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitStatus {
    #[serde(default)]
    pub context: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub target_url: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CombinedStatus {
    pub sha: String,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub statuses: Option<Vec<CommitStatus>>,
    #[serde(default)]
    pub total_count: Option<i64>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionSecret {
    pub name: String,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionVariable {
    pub name: String,
    pub data: String,
    #[serde(default)]
    pub owner_id: Option<i64>,
    #[serde(default)]
    pub repo_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionArtifact {
    pub id: i64,
    pub name: String,
    pub run_id: i64,
    pub size_in_bytes: i64,
    pub archive_download_url: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub expired: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitignoreTemplateInfo {
    pub name: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LicenseTemplate {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LicenseTemplateInfo {
    pub key: String,
    pub name: String,
    pub body: String,
    #[serde(default)]
    pub implementation: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeployKey {
    pub id: i64,
    pub title: String,
    pub key: String,
    #[serde(default)]
    pub key_id: Option<i64>,
    #[serde(default)]
    pub read_only: Option<bool>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Content {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(rename = "type")]
    pub entry_type: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub encoding: Option<String>,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub size: Option<i64>,
    #[serde(default)]
    pub sha: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DispatchWorkflowOption {
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inputs: Option<std::collections::BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub return_run_info: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct ActionRunFilters {
    pub statuses: Vec<String>,
    pub events: Vec<String>,
    pub run_number: Option<i64>,
    pub head_sha: Option<String>,
    pub reference: Option<String>,
    pub workflow_id: Option<String>,
    pub since: Option<String>,
    pub before: Option<String>,
}

impl ActionRunFilters {
    pub fn to_query(&self) -> String {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        if !self.statuses.is_empty() {
            query.append_pair("status", &self.statuses.join(","));
        }
        if !self.events.is_empty() {
            query.append_pair("event", &self.events.join(","));
        }
        if let Some(value) = self.run_number {
            query.append_pair("run_number", &value.to_string());
        }
        for (name, value) in [
            ("head_sha", self.head_sha.as_deref()),
            ("ref", self.reference.as_deref()),
            ("workflow_id", self.workflow_id.as_deref()),
        ] {
            if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
                query.append_pair(name, value);
            }
        }

        query.finish()
    }
}

impl ForgejoClient {
    pub fn list_workflow_files(
        &self,
        owner: &str,
        repo: &str,
        reference: Option<&str>,
    ) -> Result<Vec<Content>, ApiError> {
        let mut results = Vec::new();
        for base in [".forgejo/workflows", ".gitea/workflows"] {
            let path = if let Some(reference) = reference.filter(|value| !value.trim().is_empty()) {
                format!(
                    "/repos/{owner}/{repo}/contents/{base}?ref={}",
                    url::form_urlencoded::byte_serialize(reference.as_bytes()).collect::<String>()
                )
            } else {
                format!("/repos/{owner}/{repo}/contents/{base}")
            };

            match self.get_json::<Vec<Content>>(&path) {
                Ok(mut files) => results.append(&mut files),
                Err(ApiError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }

        Ok(results)
    }

    pub fn get_workflow_file(
        &self,
        owner: &str,
        repo: &str,
        workflow_file: &str,
        reference: Option<&str>,
    ) -> Result<Content, ApiError> {
        let path = if let Some(reference) = reference.filter(|value| !value.trim().is_empty()) {
            format!(
                "/repos/{owner}/{repo}/contents/{workflow_file}?ref={}",
                url::form_urlencoded::byte_serialize(reference.as_bytes()).collect::<String>()
            )
        } else {
            format!("/repos/{owner}/{repo}/contents/{workflow_file}")
        };

        self.get_json(&path)
    }

    pub fn dispatch_workflow(
        &self,
        owner: &str,
        repo: &str,
        workflow_file: &str,
        payload: &DispatchWorkflowOption,
    ) -> Result<Option<ActionRun>, ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/actions/workflows/{workflow_file}/dispatches"),
            Some(payload),
        )
    }

    pub fn list_runs(
        &self,
        owner: &str,
        repo: &str,
        filters: &ActionRunFilters,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<ActionRun>, ApiError> {
        let query = filters.to_query();
        let response: ActionRunList = self.get_json(&format!(
            "/repos/{owner}/{repo}/actions/runs?{query}&page={page}&limit={per_page}"
        ))?;
        Ok(response.workflow_runs)
    }

    pub fn get_run(&self, owner: &str, repo: &str, run_id: i64) -> Result<ActionRun, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}/actions/runs/{run_id}"))
    }

    pub fn cancel_run(&self, owner: &str, repo: &str, run_id: i64) -> Result<(), ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/actions/runs/{run_id}/cancel"),
            None::<&serde_json::Value>,
        )
    }

    pub fn rerun_run(&self, owner: &str, repo: &str, run_id: i64) -> Result<(), ApiError> {
        self.request(
            Method::Post,
            &format!("/repos/{owner}/{repo}/actions/runs/{run_id}/rerun"),
            None::<&serde_json::Value>,
        )
    }

    pub fn list_secrets(
        &self,
        owner: &str,
        repo: &str,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<ActionSecret>, ApiError> {
        self.get_page(
            &format!("/repos/{owner}/{repo}/actions/secrets"),
            page,
            per_page,
        )
    }

    pub fn set_secret(
        &self,
        owner: &str,
        repo: &str,
        name: &str,
        value: &str,
    ) -> Result<(), ApiError> {
        self.request(
            Method::Put,
            &format!("/repos/{owner}/{repo}/actions/secrets/{name}"),
            Some(&serde_json::json!({ "data": value })),
        )
    }

    pub fn delete_secret(&self, owner: &str, repo: &str, name: &str) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}/actions/secrets/{name}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn list_variables(
        &self,
        owner: &str,
        repo: &str,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<ActionVariable>, ApiError> {
        self.get_page(
            &format!("/repos/{owner}/{repo}/actions/variables"),
            page,
            per_page,
        )
    }

    pub fn get_variable(
        &self,
        owner: &str,
        repo: &str,
        name: &str,
    ) -> Result<ActionVariable, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}/actions/variables/{name}"))
    }

    pub fn set_variable(
        &self,
        owner: &str,
        repo: &str,
        name: &str,
        value: &str,
    ) -> Result<(), ApiError> {
        self.request(
            Method::Put,
            &format!("/repos/{owner}/{repo}/actions/variables/{name}"),
            Some(&serde_json::json!({ "value": value })),
        )
    }

    pub fn delete_variable(&self, owner: &str, repo: &str, name: &str) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}/actions/variables/{name}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn delete_run(&self, owner: &str, repo: &str, run_id: i64) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/repos/{owner}/{repo}/actions/runs/{run_id}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn list_run_jobs(
        &self,
        owner: &str,
        repo: &str,
        run_id: i64,
    ) -> Result<Vec<ActionRunJob>, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}/actions/runs/{run_id}/jobs"))
    }

    pub fn get_job(&self, owner: &str, repo: &str, job_id: i64) -> Result<ActionRunJob, ApiError> {
        self.get_json(&format!("/repos/{owner}/{repo}/actions/jobs/{job_id}"))
    }

    pub fn get_run_logs(&self, owner: &str, repo: &str, run_id: i64) -> Result<Vec<u8>, ApiError> {
        let response = self.transport.send(ApiRequest {
            method: Method::Get,
            url: format!(
                "{}/api/v1/repos/{owner}/{repo}/actions/runs/{run_id}/logs",
                self.base_url.trim_end_matches('/')
            ),
            headers: vec![
                (
                    "Authorization".to_string(),
                    format!("token {}", self.token.as_str()),
                ),
                ("Accept".to_string(), "application/zip".to_string()),
            ],
            body: None,
        })?;

        if !response.is_success() {
            return Err(error_from_response(&response));
        }

        Ok(response.bytes)
    }

    pub fn get_job_logs(
        &self,
        owner: &str,
        repo: &str,
        job_id: i64,
        options: &JobLogOptions,
    ) -> Result<Vec<u8>, ApiError> {
        let query = options.to_query();
        let path = if query.is_empty() {
            format!("/repos/{owner}/{repo}/actions/jobs/{job_id}/logs")
        } else {
            format!("/repos/{owner}/{repo}/actions/jobs/{job_id}/logs?{query}")
        };
        let accept = if options.ndjson {
            "application/x-ndjson"
        } else {
            "text/plain"
        };
        let response = self.transport.send(ApiRequest {
            method: Method::Get,
            url: format!("{}/api/v1{path}", self.base_url.trim_end_matches('/')),
            headers: vec![
                (
                    "Authorization".to_string(),
                    format!("token {}", self.token.as_str()),
                ),
                ("Accept".to_string(), accept.to_string()),
            ],
            body: None,
        })?;

        if !response.is_success() {
            return Err(error_from_response(&response));
        }

        Ok(response.bytes)
    }

    pub fn list_run_artifacts(
        &self,
        owner: &str,
        repo: &str,
        run_id: i64,
    ) -> Result<Vec<ActionArtifact>, ApiError> {
        self.get_json(&format!(
            "/repos/{owner}/{repo}/actions/runs/{run_id}/artifacts"
        ))
    }

    pub fn download_artifact(
        &self,
        artifact: &ActionArtifact,
        destination: &std::path::Path,
    ) -> Result<(), ApiError> {
        let response = self.transport.send(ApiRequest {
            method: Method::Get,
            url: artifact.archive_download_url.clone(),
            headers: vec![
                (
                    "Authorization".to_string(),
                    format!("token {}", self.token.as_str()),
                ),
                ("Accept".to_string(), "application/zip".to_string()),
            ],
            body: None,
        })?;

        if !response.is_success() {
            return Err(error_from_response(&response));
        }

        std::fs::write(destination, response.bytes)
            .map_err(|error| ApiError::Transport(error.to_string()))?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Organization {
    pub id: i64,
    pub username: String,
    #[serde(default)]
    pub full_name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub visibility: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub created: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CreateOrgOption {
    pub username: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_admin_change_team_access: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicKey {
    pub id: i64,
    pub title: String,
    pub key: String,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub read_only: Option<bool>,
    #[serde(default)]
    pub verified: Option<bool>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateKeyOption {
    pub title: String,
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GPGKey {
    pub id: i64,
    pub key_id: String,
    #[serde(default)]
    pub public_key: Option<String>,
    #[serde(default)]
    pub verified: Option<bool>,
    #[serde(default)]
    pub can_sign: Option<bool>,
    #[serde(default)]
    pub can_encrypt_comms: Option<bool>,
    #[serde(default)]
    pub can_encrypt_storage: Option<bool>,
    #[serde(default)]
    pub can_certify: Option<bool>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateGPGKeyOption {
    pub armored_public_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub armored_signature: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UserSearchResults {
    pub ok: bool,
    pub data: Vec<User>,
}

impl ForgejoClient {
    pub fn list_organizations(
        &self,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<Organization>, ApiError> {
        self.get_page("/orgs", page, per_page)
    }

    pub fn list_authenticated_organizations(
        &self,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<Organization>, ApiError> {
        self.get_page("/user/orgs", page, per_page)
    }

    pub fn get_organization(&self, owner: &str) -> Result<Organization, ApiError> {
        self.get_json(&format!("/orgs/{owner}"))
    }

    pub fn create_organization(&self, payload: &CreateOrgOption) -> Result<Organization, ApiError> {
        self.request(Method::Post, "/orgs", Some(payload))
    }

    pub fn list_organization_members(
        &self,
        owner: &str,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<User>, ApiError> {
        self.get_page(&format!("/orgs/{owner}/members"), page, per_page)
    }

    pub fn get_user(&self, username: &str) -> Result<User, ApiError> {
        if username.eq_ignore_ascii_case("me") {
            return self.get_json("/user");
        }

        self.get_json(&format!("/users/{username}"))
    }

    pub fn search_users(
        &self,
        query: &str,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<User>, ApiError> {
        let query = url::form_urlencoded::byte_serialize(query.as_bytes()).collect::<String>();
        let response: UserSearchResults = self.get_json(&format!(
            "/users/search?q={query}&page={page}&limit={per_page}"
        ))?;
        Ok(response.data)
    }

    pub fn list_ssh_keys(&self) -> Result<Vec<PublicKey>, ApiError> {
        self.get_json("/user/keys")
    }

    pub fn add_ssh_key(&self, payload: &CreateKeyOption) -> Result<PublicKey, ApiError> {
        self.request(Method::Post, "/user/keys", Some(payload))
    }

    pub fn delete_ssh_key(&self, id: i64) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/user/keys/{id}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn list_gpg_keys(&self) -> Result<Vec<GPGKey>, ApiError> {
        self.get_json("/user/gpg_keys")
    }

    pub fn add_gpg_key(&self, payload: &CreateGPGKeyOption) -> Result<GPGKey, ApiError> {
        self.request(Method::Post, "/user/gpg_keys", Some(payload))
    }

    pub fn delete_gpg_key(&self, id: i64) -> Result<(), ApiError> {
        self.request(
            Method::Delete,
            &format!("/user/gpg_keys/{id}"),
            None::<&serde_json::Value>,
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationSubject {
    pub title: String,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub latest_comment_url: Option<String>,
    #[serde(default)]
    pub latest_comment_html_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationThread {
    pub id: i64,
    pub unread: bool,
    pub pinned: bool,
    pub subject: NotificationSubject,
    #[serde(default)]
    pub repository: Option<Repository>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NotificationFilters {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub status_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subject_types: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

impl NotificationFilters {
    pub fn to_query(&self, all: bool) -> String {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("all", if all { "true" } else { "false" });
        if !self.status_types.is_empty() {
            query.append_pair("status-types", &self.status_types.join(","));
        }
        if !self.subject_types.is_empty() {
            query.append_pair("subject-type", &self.subject_types.join(","));
        }
        for (name, value) in [
            ("since", self.since.as_deref()),
            ("before", self.before.as_deref()),
        ] {
            if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
                query.append_pair(name, value);
            }
        }

        query.finish()
    }
}

#[derive(Debug, Clone, Default)]
pub struct SearchIssueFilters {
    pub state: Option<String>,
    pub labels: Vec<String>,
    pub milestones: Vec<String>,
    pub search: Option<String>,
    pub issue_type: Option<String>,
    pub since: Option<String>,
    pub before: Option<String>,
    pub assigned: bool,
    pub created: bool,
    pub mentioned: bool,
    pub review_requested: bool,
    pub reviewed: bool,
    pub owner: Option<String>,
    pub sort: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SearchRepoFilters {
    pub query: Option<String>,
    pub topic: Option<bool>,
    pub include_description: Option<bool>,
    pub private: Option<bool>,
    pub archived: Option<bool>,
    pub fork: Option<bool>,
    pub template: Option<bool>,
    pub sort: Option<String>,
    pub order: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RepoSearchResults {
    pub ok: bool,
    pub data: Vec<Repository>,
}

impl ForgejoClient {
    pub fn api_request(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value, ApiError> {
        self.request(method, path, body)
    }

    pub fn api_request_with_headers_raw(
        &self,
        method: Method,
        path: &str,
        headers: &[(String, String)],
        body: Option<&serde_json::Value>,
    ) -> Result<ApiResponse, ApiError> {
        let body = body
            .map(serde_json::to_string)
            .transpose()?
            .filter(|body| !body.trim().is_empty());
        let response = self.send_request_with_headers(method, path, headers, body)?;

        if !response.is_success() {
            return Err(error_from_response(&response));
        }

        Ok(response)
    }

    pub fn api_request_with_headers(
        &self,
        method: Method,
        path: &str,
        headers: &[(String, String)],
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value, ApiError> {
        let body = body
            .map(serde_json::to_string)
            .transpose()?
            .filter(|body| !body.trim().is_empty());
        let response = self.send_request_with_headers(method, path, headers, body)?;

        if !response.is_success() {
            return Err(error_from_response(&response));
        }

        response.json()
    }

    pub fn count_new_notifications(&self) -> Result<i64, ApiError> {
        let response: serde_json::Value = self.get_json("/notifications/new")?;
        Ok(response
            .get("new")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0))
    }

    pub fn list_notifications(
        &self,
        filters: &NotificationFilters,
        all: bool,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<NotificationThread>, ApiError> {
        let query = filters.to_query(all);
        self.get_page(&format!("/notifications?{query}"), page, per_page)
    }

    pub fn get_notification(&self, id: i64) -> Result<NotificationThread, ApiError> {
        self.get_json(&format!("/notifications/threads/{id}"))
    }

    pub fn mark_notifications(
        &self,
        last_read_at: Option<&str>,
        all: bool,
        status_types: &[String],
        to_status: &str,
    ) -> Result<Vec<NotificationThread>, ApiError> {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        if let Some(last_read_at) = last_read_at.filter(|value| !value.trim().is_empty()) {
            query.append_pair("last_read_at", last_read_at);
        }
        query.append_pair("all", if all { "true" } else { "false" });
        if !status_types.is_empty() {
            query.append_pair("status-types", &status_types.join(","));
        }
        query.append_pair("to-status", to_status);

        self.request(
            Method::Put,
            &format!("/notifications?{}", query.finish()),
            None::<&serde_json::Value>,
        )
    }

    pub fn mark_notification(
        &self,
        id: i64,
        to_status: &str,
    ) -> Result<NotificationThread, ApiError> {
        self.request(
            Method::Patch,
            &format!("/notifications/threads/{id}?to-status={to_status}"),
            None::<&serde_json::Value>,
        )
    }

    pub fn search_repositories(
        &self,
        filters: &SearchRepoFilters,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<Repository>, ApiError> {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        if let Some(value) = filters
            .query
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            query.append_pair("q", value);
        }
        if let Some(value) = filters.topic {
            query.append_pair("topic", if value { "true" } else { "false" });
        }
        if let Some(value) = filters.include_description {
            query.append_pair("includeDesc", if value { "true" } else { "false" });
        }
        if let Some(value) = filters.private {
            query.append_pair("is_private", if value { "true" } else { "false" });
        }
        if let Some(value) = filters.archived {
            query.append_pair("archived", if value { "true" } else { "false" });
        }
        if let Some(value) = filters.fork {
            query.append_pair("fork", if value { "true" } else { "false" });
        }
        if let Some(value) = filters.template {
            query.append_pair("template", if value { "true" } else { "false" });
        }
        for (name, value) in [
            ("sort", filters.sort.as_deref()),
            ("order", filters.order.as_deref()),
        ] {
            if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
                query.append_pair(name, value);
            }
        }
        query.append_pair("page", &page.to_string());
        query.append_pair("limit", &per_page.to_string());

        let response: RepoSearchResults =
            self.get_json(&format!("/repos/search?{}", query.finish()))?;
        Ok(response.data)
    }

    pub fn search_issues(
        &self,
        filters: &SearchIssueFilters,
        page: u32,
        per_page: u32,
    ) -> Result<Vec<Issue>, ApiError> {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        if let Some(value) = filters
            .state
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            query.append_pair("state", value);
        }
        if !filters.labels.is_empty() {
            query.append_pair("labels", &filters.labels.join(","));
        }
        if !filters.milestones.is_empty() {
            query.append_pair("milestones", &filters.milestones.join(","));
        }
        if let Some(value) = filters
            .search
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            query.append_pair("q", value);
        }
        if let Some(value) = filters
            .issue_type
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            query.append_pair("type", value);
        }
        for (name, value) in [
            ("since", filters.since.as_deref()),
            ("before", filters.before.as_deref()),
            ("owner", filters.owner.as_deref()),
            ("sort", filters.sort.as_deref()),
        ] {
            if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
                query.append_pair(name, value);
            }
        }
        if filters.assigned {
            query.append_pair("assigned", "true");
        }
        if filters.created {
            query.append_pair("created", "true");
        }
        if filters.mentioned {
            query.append_pair("mentioned", "true");
        }
        if filters.review_requested {
            query.append_pair("review_requested", "true");
        }
        if filters.reviewed {
            query.append_pair("reviewed", "true");
        }
        query.append_pair("page", &page.to_string());
        query.append_pair("limit", &per_page.to_string());

        self.get_json(&format!("/repos/issues/search?{}", query.finish()))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;
    use serde_json::json;

    struct MockTransport {
        requests: Mutex<Vec<ApiRequest>>,
        responses: Mutex<VecDeque<ApiResponse>>,
    }

    impl MockTransport {
        fn new(responses: Vec<ApiResponse>) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                responses: Mutex::new(responses.into()),
            }
        }
    }

    impl HttpTransport for MockTransport {
        fn send(&self, request: ApiRequest) -> Result<ApiResponse, ApiError> {
            self.requests.lock().unwrap().push(request);
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| ApiError::Transport("missing mock response".to_string()))
        }

        fn send_multipart(
            &self,
            request: ApiRequest,
            _file_path: &std::path::Path,
        ) -> Result<ApiResponse, ApiError> {
            self.send(request)
        }
    }

    fn auth() -> ResolvedAuth {
        crate::auth::resolve_auth(
            &crate::auth::AuthConfig::default(),
            Some("codeberg.org"),
            Some("secret-token"),
            None,
            None,
        )
        .unwrap()
    }

    fn response(status: u16, body: &str) -> ApiResponse {
        ApiResponse {
            status,
            headers: vec![],
            body: body.to_string(),
            bytes: body.as_bytes().to_vec(),
        }
    }

    const USER_JSON: &str = r##"{
        "id": 1,
        "login": "octocat",
        "full_name": "Octo Cat",
        "avatar_url": "https://codeberg.org/avatars/octocat",
        "html_url": "https://codeberg.org/octocat"
    }"##;

    #[test]
    fn builds_authenticated_api_request() {
        let transport = Arc::new(MockTransport::new(vec![response(200, USER_JSON)]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let user: User = client.get_json("/user").unwrap();

        assert_eq!(user.login.as_deref(), Some("octocat"));

        let transport = Arc::new(MockTransport::new(vec![response(200, USER_JSON)]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let _: User = client.get_json("/user").unwrap();

        let requests = transport.requests.lock().unwrap();
        let request = requests.first().unwrap();
        assert_eq!(request.method, Method::Get);
        assert_eq!(request.url, "https://codeberg.org/api/v1/user");
        assert!(
            request
                .headers
                .iter()
                .any(|(name, value)| name == "Authorization" && value == "token secret-token")
        );
        assert!(
            request
                .headers
                .iter()
                .any(|(name, value)| name == "Accept" && value == "application/json")
        );
        assert_eq!(request.body, None);
    }

    #[test]
    fn debug_does_not_expose_token() {
        let client = ForgejoClient::with_transport(auth(), Arc::new(MockTransport::new(vec![])));
        let rendered = format!("{client:?}");
        assert!(rendered.contains("***"));
        assert!(!rendered.contains("secret-token"));
    }

    #[test]
    fn request_encodes_json_body() {
        let transport = Arc::new(MockTransport::new(vec![response(
            201,
            r##"{"id":1,"name":"bug","color":"#ff0000"}"##,
        )]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let payload = json!({"name": "bug", "color": "#ff0000"});
        let label: Label = client
            .request(Method::Post, "/repos/owner/repo/labels", Some(&payload))
            .unwrap();

        assert_eq!(label.name, "bug");
        let request = transport.requests.lock().unwrap().remove(0);
        assert_eq!(request.method, Method::Post);
        assert_eq!(
            request.url,
            "https://codeberg.org/api/v1/repos/owner/repo/labels"
        );
        assert!(
            request
                .body
                .as_deref()
                .is_some_and(|body| body.contains(r##"#ff0000"##))
        );
    }

    const REPO_JSON: &str = r##"{
        "id": 1,
        "owner": {
            "id": 1,
            "login": "owner",
            "full_name": "Owner",
            "avatar_url": "https://codeberg.org/avatars/owner",
            "html_url": "https://codeberg.org/owner"
        },
        "name": "repo",
        "full_name": "owner/repo",
        "private": false,
        "fork": false,
        "archived": false,
        "description": "Test repository",
        "default_branch": "main",
        "html_url": "https://codeberg.org/owner/repo",
        "clone_url": "https://codeberg.org/owner/repo.git",
        "ssh_url": "git@codeberg.org:owner/repo.git"
    }"##;

    #[test]
    fn gets_and_lists_repositories() {
        let transport = Arc::new(MockTransport::new(vec![response(200, REPO_JSON)]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let repo = client.get_repository("owner", "repo").unwrap();

        assert_eq!(repo.full_name, "owner/repo");
        assert_eq!(repo.owner.login.as_deref(), Some("owner"));
        assert_eq!(
            repo.clone_url.as_deref(),
            Some("https://codeberg.org/owner/repo.git")
        );
        assert_eq!(
            repo.ssh_url.as_deref(),
            Some("git@codeberg.org:owner/repo.git")
        );
    }

    #[test]
    fn lists_repositories_for_users_and_organizations() {
        let transport = Arc::new(MockTransport::new(vec![response(
            200,
            &format!("[{REPO_JSON}]"),
        )]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let repos = client.list_repositories(Some("owner"), 1, 30).unwrap();
        assert_eq!(repos.len(), 1);

        let transport = Arc::new(MockTransport::new(vec![
            response(404, r#"{"message":"not found"}"#),
            response(200, &format!("[{REPO_JSON}]")),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let repos = client.list_repositories(Some("group"), 1, 30).unwrap();
        assert_eq!(repos.len(), 1);

        let requests = transport.requests.lock().unwrap();
        assert_eq!(
            requests[0].url,
            "https://codeberg.org/api/v1/users/group/repos?page=1&limit=30"
        );
        assert_eq!(
            requests[1].url,
            "https://codeberg.org/api/v1/orgs/group/repos?page=1&limit=30"
        );
    }

    const ISSUE_JSON: &str = r##"{
        "id": 1,
        "number": 1,
        "title": "Test issue",
        "state": "open",
        "body": "Issue body",
        "user": {
            "id": 1,
            "login": "octocat"
        },
        "assignees": [
            {
                "id": 2,
                "login": "assignee"
            }
        ],
        "labels": [
            {
                "id": 1,
                "name": "bug",
                "color": "#ff0000"
            }
        ],
        "milestone": {
            "id": 1,
            "title": "v1.0"
        },
        "html_url": "https://codeberg.org/owner/repo/issues/1",
        "url": "https://codeberg.org/api/v1/repos/owner/repo/issues/1",
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-02T00:00:00Z",
        "closed_at": null,
        "is_locked": false,
        "pin_order": 1
    }"##;

    const COMMENT_JSON: &str = r##"{
        "id": 1,
        "body": "Test comment",
        "user": {
            "id": 1,
            "login": "octocat"
        },
        "html_url": "https://codeberg.org/owner/repo/issues/1#issuecomment-1",
        "issue_url": "https://codeberg.org/owner/repo/issues/1",
        "pull_request_url": "",
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z"
    }"##;

    #[test]
    fn encodes_issue_filters() {
        let filters = IssueFilters {
            state: Some("open".to_string()),
            labels: vec!["bug".to_string(), "ui".to_string()],
            search: Some("login bug".to_string()),
            issue_type: Some("issues".to_string()),
            milestones: vec!["v1.0".to_string()],
            since: Some("2026-01-01T00:00:00Z".to_string()),
            before: Some("2026-01-02T00:00:00Z".to_string()),
            created_by: Some("octocat".to_string()),
            assigned_by: Some("assignee".to_string()),
            mentioned_by: Some("reviewer".to_string()),
        };

        let query = filters.to_query();
        assert!(query.contains("state=open"));
        assert!(query.contains("labels=bug%2Cui"));
        assert!(query.contains("q=login+bug"));
        assert!(query.contains("type=issues"));
        assert!(query.contains("milestones=v1.0"));
        assert!(query.contains("since=2026-01-01T00%3A00%3A00Z"));
        assert!(query.contains("before=2026-01-02T00%3A00%3A00Z"));
        assert!(query.contains("created_by=octocat"));
        assert!(query.contains("assigned_by=assignee"));
        assert!(query.contains("mentioned_by=reviewer"));
    }

    #[test]
    fn lists_and_gets_issues() {
        let transport = Arc::new(MockTransport::new(vec![response(200, ISSUE_JSON)]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let issue = client.get_issue("owner", "repo", 1).unwrap();

        assert_eq!(issue.number, 1);
        assert_eq!(issue.title, "Test issue");
        assert_eq!(issue.state, "open");
        assert_eq!(issue.body.as_deref(), Some("Issue body"));
        assert_eq!(
            issue.user.as_ref().unwrap().login.as_deref(),
            Some("octocat")
        );
        assert_eq!(issue.labels.as_ref().unwrap().len(), 1);
        assert_eq!(issue.milestone.as_ref().unwrap().title, "v1.0");

        let transport = Arc::new(MockTransport::new(vec![response(
            200,
            &format!("[{ISSUE_JSON}]"),
        )]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let filters = IssueFilters {
            state: Some("open".to_string()),
            issue_type: Some("issues".to_string()),
            ..Default::default()
        };
        let issues = client
            .list_issues("owner", "repo", &filters, 1, 30)
            .unwrap();
        assert_eq!(issues.len(), 1);
    }

    const PR_JSON: &str = r##"{
        "id": 1,
        "number": 1,
        "title": "Test pull request",
        "state": "open",
        "body": "Pull request body",
        "user": {
            "id": 1,
            "login": "octocat"
        },
        "html_url": "https://codeberg.org/owner/repo/pulls/1",
        "url": "https://codeberg.org/api/v1/repos/owner/repo/pulls/1",
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-02T00:00:00Z",
        "closed_at": null,
        "merged_at": null,
        "merged": false,
        "draft": false,
        "mergeable": true,
        "merge_base": "abc123",
        "base": {
            "label": "main",
            "ref": "refs/heads/main",
            "sha": "def456",
            "repo_id": 1
        },
        "head": {
            "label": "feature",
            "ref": "refs/heads/feature",
            "sha": "ghi789",
            "repo_id": 1
        },
        "labels": [
            {
                "id": 1,
                "name": "enhancement",
                "color": "#00ff00"
            }
        ]
    }"##;

    const REVIEW_JSON: &str = r##"{
        "id": 1,
        "state": "APPROVED",
        "body": "Looks good",
        "user": {
            "id": 1,
            "login": "reviewer"
        },
        "commit_id": "abc123",
        "html_url": "https://codeberg.org/owner/repo/pulls/1#review-1",
        "pull_request_url": "https://codeberg.org/owner/repo/pulls/1",
        "submitted_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z",
        "official": true,
        "stale": false,
        "dismissed": false,
        "comments_count": 0
    }"##;

    #[test]
    fn encodes_pull_request_filters() {
        let filters = PullRequestFilters {
            state: Some("open".to_string()),
            sort: Some("recentupdate".to_string()),
            milestone: Some(1),
            labels: vec![1, 2],
            poster: Some("octocat".to_string()),
            base: Some("main".to_string()),
            head: Some("feature".to_string()),
        };

        let query = filters.to_query();
        assert!(query.contains("state=open"));
        assert!(query.contains("sort=recentupdate"));
        assert!(query.contains("milestone=1"));
        assert!(query.contains("labels=1%2C2"));
        assert!(query.contains("poster=octocat"));
        assert!(query.contains("base=main"));
        assert!(query.contains("head=feature"));
    }

    #[test]
    fn gets_and_lists_pull_requests() {
        let transport = Arc::new(MockTransport::new(vec![response(200, PR_JSON)]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let pr = client.get_pull_request("owner", "repo", 1).unwrap();

        assert_eq!(pr.number, 1);
        assert_eq!(pr.title, "Test pull request");
        assert_eq!(pr.state, "open");
        assert_eq!(pr.body.as_deref(), Some("Pull request body"));
        assert_eq!(pr.user.as_ref().unwrap().login.as_deref(), Some("octocat"));
        assert_eq!(pr.base.as_ref().unwrap().label, "main");
        assert_eq!(pr.head.as_ref().unwrap().label, "feature");
        assert_eq!(pr.mergeable, Some(true));
        assert_eq!(pr.merged, Some(false));
        assert_eq!(pr.draft, Some(false));

        let transport = Arc::new(MockTransport::new(vec![response(
            200,
            &format!("[{PR_JSON}]"),
        )]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let filters = PullRequestFilters {
            state: Some("open".to_string()),
            ..Default::default()
        };
        let prs = client
            .list_pull_requests("owner", "repo", &filters, 1, 30)
            .unwrap();
        assert_eq!(prs.len(), 1);
    }

    const RELEASE_JSON: &str = r##"{
        "id": 1,
        "tag_name": "v1.0.0",
        "name": "v1.0.0",
        "body": "First release",
        "draft": false,
        "prerelease": false,
        "created_at": "2026-01-01T00:00:00Z",
        "published_at": "2026-01-01T00:00:00Z",
        "assets": [
            {
                "id": 1,
                "name": "binary.zip",
                "size": 1234,
                "browser_download_url": "https://codeberg.org/owner/repo/releases/download/v1.0.0/binary.zip",
                "download_count": 0,
                "kind": "attachment"
            }
        ],
        "html_url": "https://codeberg.org/owner/repo/releases/tag/v1.0.0",
        "target_commitish": "main",
        "url": "https://codeberg.org/api/v1/repos/owner/repo/releases/1"
    }"##;

    const ATTACHMENT_JSON: &str = r##"{
        "id": 1,
        "name": "binary.zip",
        "size": 1234,
        "browser_download_url": "https://codeberg.org/owner/repo/releases/download/v1.0.0/binary.zip",
        "download_count": 0,
        "kind": "attachment"
    }"##;

    const LABEL_JSON: &str = r##"{
        "id": 1,
        "name": "bug",
        "color": "#ff0000",
        "description": "Something is broken",
        "exclusive": false,
        "is_archived": false,
        "url": "https://codeberg.org/owner/repo/labels/1"
    }"##;

    const RUN_JSON: &str = r##"{
        "id": 1,
        "title": "Build",
        "status": "success",
        "workflow_id": "build.yml",
        "index_in_repo": 1,
        "event": "push",
        "trigger_event": "push",
        "prettyref": "refs/heads/main",
        "commit_sha": "abc123",
        "html_url": "https://codeberg.org/owner/repo/actions/runs/1",
        "created": "2026-01-01T00:00:00Z",
        "started": "2026-01-01T00:00:01Z",
        "stopped": "2026-01-01T00:01:00Z",
        "updated": "2026-01-01T00:01:00Z",
        "duration": 59000000000
    }"##;

    const RUN_JOB_JSON: &str = r##"{
        "id": 1,
        "name": "build",
        "status": "success",
        "run_id": 1,
        "attempt": 1,
        "task_id": 1,
        "needs": [],
        "runs_on": ["ubuntu-latest"],
        "html_url": "https://codeberg.org/owner/repo/actions/runs/1/jobs/1",
        "steps": [
            {
                "name": "Build",
                "number": 1,
                "status": "success",
                "started": "2026-01-01T00:00:01Z",
                "stopped": "2026-01-01T00:00:30Z"
            }
        ]
    }"##;

    const ARTIFACT_JSON: &str = r##"{
        "id": 1,
        "name": "build-output",
        "run_id": 1,
        "size_in_bytes": 1234,
        "archive_download_url": "https://codeberg.org/owner/repo/actions/artifacts/1/zip",
        "created_at": "2026-01-01T00:01:00Z",
        "updated_at": "2026-01-01T00:01:00Z",
        "expires_at": "2026-02-01T00:00:00Z",
        "expired": false
    }"##;

    const CONTENT_JSON: &str = r##"{
        "name": "build.yml",
        "path": ".forgejo/workflows/build.yml",
        "type": "file",
        "kind": "file",
        "content": "bmFtZTogQnVpbGQ=",
        "encoding": "base64",
        "download_url": "https://codeberg.org/owner/repo/raw/branch/main/.forgejo/workflows/build.yml",
        "html_url": "https://codeberg.org/owner/repo/src/branch/main/.forgejo/workflows/build.yml",
        "size": 12,
        "sha": "abc123"
    }"##;

    #[test]
    fn encodes_action_run_filters() {
        let filters = ActionRunFilters {
            statuses: vec!["success".to_string(), "failure".to_string()],
            events: vec!["push".to_string(), "pull_request".to_string()],
            run_number: Some(1),
            head_sha: Some("abc123".to_string()),
            reference: Some("refs/heads/main".to_string()),
            workflow_id: Some("build.yml".to_string()),
            since: None,
            before: None,
        };

        let query = filters.to_query();
        assert!(query.contains("status=success%2Cfailure"));
        assert!(query.contains("event=push%2Cpull_request"));
        assert!(query.contains("run_number=1"));
        assert!(query.contains("head_sha=abc123"));
        assert!(query.contains("ref=refs%2Fheads%2Fmain"));
        assert!(query.contains("workflow_id=build.yml"));
    }

    #[test]
    fn lists_workflow_files_dispatches_and_fetches_runs() {
        let transport = Arc::new(MockTransport::new(vec![
            response(404, r#"{"message":"not found"}"#),
            response(200, &format!("[{CONTENT_JSON}]")),
            response(200, CONTENT_JSON),
            response(201, RUN_JSON),
            response(
                200,
                &format!(r#"{{"total_count":1,"workflow_runs":[{RUN_JSON}]}}"#),
            ),
            response(200, RUN_JSON),
            response(200, &format!("[{RUN_JOB_JSON}]")),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());

        let files = client
            .list_workflow_files("owner", "repo", Some("main"))
            .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, ".forgejo/workflows/build.yml");

        let file = client
            .get_workflow_file(
                "owner",
                "repo",
                ".forgejo/workflows/build.yml",
                Some("main"),
            )
            .unwrap();
        assert_eq!(file.path, ".forgejo/workflows/build.yml");

        let dispatch = DispatchWorkflowOption {
            reference: "main".to_string(),
            inputs: Some(std::collections::BTreeMap::from([(
                "environment".to_string(),
                "production".to_string(),
            )])),
            return_run_info: Some(true),
        };
        let run = client
            .dispatch_workflow("owner", "repo", ".forgejo/workflows/build.yml", &dispatch)
            .unwrap()
            .unwrap();
        assert_eq!(run.id, 1);

        let filters = ActionRunFilters {
            statuses: vec!["success".to_string()],
            ..Default::default()
        };
        let runs = client.list_runs("owner", "repo", &filters, 1, 50).unwrap();
        assert_eq!(runs.len(), 1);

        let run = client.get_run("owner", "repo", 1).unwrap();
        assert_eq!(run.status, "success");

        let jobs = client.list_run_jobs("owner", "repo", 1).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].steps.as_ref().unwrap().len(), 1);
    }

    #[test]
    fn gets_run_and_job_logs() {
        let transport = Arc::new(MockTransport::new(vec![
            response(200, "binary-content"),
            response(200, "build output"),
            response(200, r#"{"time":"2026-01-01T00:00:01Z","content":"hello"}"#),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());

        let logs = client.get_run_logs("owner", "repo", 1).unwrap();
        assert_eq!(logs, b"binary-content");

        let logs = client
            .get_job_logs("owner", "repo", 1, &JobLogOptions::default())
            .unwrap();
        assert_eq!(logs, b"build output");

        let options = JobLogOptions {
            attempt: Some(2),
            step: Some(1),
            query: Some("error".to_string()),
            case_insensitive: true,
            ndjson: true,
        };
        let logs = client.get_job_logs("owner", "repo", 1, &options).unwrap();
        assert!(String::from_utf8_lossy(&logs).contains("hello"));

        let request = transport.requests.lock().unwrap().remove(0);
        assert_eq!(request.method, Method::Get);
        assert_eq!(
            request.url,
            "https://codeberg.org/api/v1/repos/owner/repo/actions/runs/1/logs"
        );
        assert!(
            request
                .headers
                .iter()
                .any(|(name, value)| name == "Accept" && value == "application/zip")
        );

        let request = transport.requests.lock().unwrap().remove(0);
        assert_eq!(request.method, Method::Get);
        assert_eq!(
            request.url,
            "https://codeberg.org/api/v1/repos/owner/repo/actions/jobs/1/logs"
        );

        let request = transport.requests.lock().unwrap().remove(0);
        assert_eq!(
            request.url,
            "https://codeberg.org/api/v1/repos/owner/repo/actions/jobs/1/logs?attempt=2&step=1&q=error&qi=true&format=ndjson"
        );
    }

    #[test]
    fn lists_and_downloads_run_artifacts() {
        let transport = Arc::new(MockTransport::new(vec![
            response(200, &format!("[{ARTIFACT_JSON}]")),
            response(200, "artifact-content"),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());

        let artifacts = client.list_run_artifacts("owner", "repo", 1).unwrap();
        assert_eq!(artifacts.len(), 1);
        assert_eq!(artifacts[0].name, "build-output");

        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("build-output.zip");
        client
            .download_artifact(&artifacts[0], &destination)
            .unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"artifact-content");
    }

    const ORG_JSON: &str = r##"{
        "id": 1,
        "username": "group",
        "name": "group",
        "full_name": "Group",
        "description": "Organization",
        "email": "group@example.com",
        "website": "https://group.example",
        "location": "Everywhere",
        "visibility": "public",
        "created": "2026-01-01T00:00:00Z"
    }"##;

    const SSH_KEY_JSON: &str = r##"{
        "id": 1,
        "title": "laptop",
        "key": "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ1",
        "fingerprint": "SHA256:abc",
        "read_only": false,
        "verified": true,
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z"
    }"##;

    const GPG_KEY_JSON: &str = r##"{
        "id": 1,
        "key_id": "ABCDEF01",
        "public_key": "-----BEGIN PGP PUBLIC KEY BLOCK-----",
        "verified": true,
        "can_sign": true,
        "can_encrypt_comms": true,
        "can_encrypt_storage": true,
        "can_certify": true,
        "created_at": "2026-01-01T00:00:00Z",
        "expires_at": null
    }"##;

    #[test]
    fn manages_organizations_users_and_keys() {
        let transport = Arc::new(MockTransport::new(vec![
            response(200, &format!("[{ORG_JSON}]")),
            response(200, ORG_JSON),
            response(201, ORG_JSON),
            response(200, &format!(r#"{{"ok":true,"data":[{USER_JSON}]}}"#)),
            response(200, USER_JSON),
            response(200, &format!("[{SSH_KEY_JSON}]")),
            response(201, SSH_KEY_JSON),
            response(204, ""),
            response(200, &format!("[{GPG_KEY_JSON}]")),
            response(201, GPG_KEY_JSON),
            response(204, ""),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());

        let organizations = client.list_organizations(1, 30).unwrap();
        assert_eq!(organizations.len(), 1);
        assert_eq!(organizations[0].username, "group");

        let organization = client.get_organization("group").unwrap();
        assert_eq!(organization.username, "group");

        let payload = CreateOrgOption {
            username: "group".to_string(),
            full_name: Some("Group".to_string()),
            ..Default::default()
        };
        let created = client.create_organization(&payload).unwrap();
        assert_eq!(created.username, "group");

        let users = client.search_users("octocat", 1, 30).unwrap();
        assert_eq!(users.len(), 1);

        let user = client.get_user("octocat").unwrap();
        assert_eq!(user.login.as_deref(), Some("octocat"));

        let keys = client.list_ssh_keys().unwrap();
        assert_eq!(keys.len(), 1);

        let payload = CreateKeyOption {
            title: "laptop".to_string(),
            key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ1".to_string(),
            read_only: Some(false),
        };
        let key = client.add_ssh_key(&payload).unwrap();
        assert_eq!(key.id, 1);

        client.delete_ssh_key(1).unwrap();

        let gpg_keys = client.list_gpg_keys().unwrap();
        assert_eq!(gpg_keys.len(), 1);

        let payload = CreateGPGKeyOption {
            armored_public_key: "-----BEGIN PGP PUBLIC KEY BLOCK-----".to_string(),
            armored_signature: None,
        };
        let gpg_key = client.add_gpg_key(&payload).unwrap();
        assert_eq!(gpg_key.key_id, "ABCDEF01");

        client.delete_gpg_key(1).unwrap();
    }

    const NOTIFICATION_JSON: &str = r##"{
        "id": 1,
        "unread": true,
        "pinned": false,
        "repository": {"id": 1, "owner": {"id": 1, "login": "owner"}, "name": "repo", "full_name": "owner/repo", "html_url": "https://codeberg.org/owner/repo"},
        "subject": {
            "title": "Test issue",
            "state": "open",
            "type": "Issue",
            "url": "https://codeberg.org/api/v1/repos/owner/repo/issues/1",
            "html_url": "https://codeberg.org/owner/repo/issues/1"
        },
        "updated_at": "2026-01-01T00:00:00Z",
        "url": "https://codeberg.org/api/v1/notifications/threads/1"
    }"##;

    #[test]
    fn calls_generic_api_and_manages_notifications() {
        let transport = Arc::new(MockTransport::new(vec![
            response(200, USER_JSON),
            response(200, &format!("[{NOTIFICATION_JSON}]")),
            response(200, NOTIFICATION_JSON),
            response(200, NOTIFICATION_JSON),
            response(205, &format!("[{NOTIFICATION_JSON}]")),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());

        let user = client
            .api_request_with_headers(
                Method::Get,
                "/user",
                &[("X-Test".to_string(), "value".to_string())],
                None,
            )
            .unwrap();
        assert_eq!(
            user.get("login").and_then(serde_json::Value::as_str),
            Some("octocat")
        );

        let filters = NotificationFilters {
            status_types: vec!["unread".to_string()],
            ..Default::default()
        };
        let notifications = client.list_notifications(&filters, false, 1, 30).unwrap();
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].subject.title, "Test issue");

        let notification = client.get_notification(1).unwrap();
        assert!(notification.unread);

        let notification = client.mark_notification(1, "read").unwrap();
        assert_eq!(notification.id, 1);

        let notifications = client.mark_notifications(None, true, &[], "read").unwrap();
        assert_eq!(notifications.len(), 1);
    }

    #[test]
    fn searches_repositories_issues_and_pull_requests() {
        let transport = Arc::new(MockTransport::new(vec![
            response(200, &format!(r#"{{"ok":true,"data":[{REPO_JSON}]}}"#)),
            response(200, &format!("[{ISSUE_JSON}]")),
            response(200, &format!("[{ISSUE_JSON}]")),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());

        let repos = client
            .search_repositories(&SearchRepoFilters::default(), 1, 30)
            .unwrap();
        assert_eq!(repos.len(), 1);

        let issues = client
            .search_issues(
                &SearchIssueFilters {
                    issue_type: Some("issues".to_string()),
                    assigned: true,
                    ..Default::default()
                },
                1,
                30,
            )
            .unwrap();
        assert_eq!(issues.len(), 1);

        let prs = client
            .search_issues(
                &SearchIssueFilters {
                    issue_type: Some("pulls".to_string()),
                    review_requested: true,
                    ..Default::default()
                },
                1,
                30,
            )
            .unwrap();
        assert_eq!(prs.len(), 1);
    }

    #[test]
    fn normalizes_label_colors() {
        assert_eq!(normalize_label_color("ff0000").unwrap(), "#ff0000");
        assert_eq!(normalize_label_color("#f00").unwrap(), "#ff0000");
        assert_eq!(normalize_label_color(" f00 ").unwrap(), "#ff0000");
        assert!(normalize_label_color("").is_err());
        assert!(normalize_label_color("red").is_err());
        assert!(normalize_label_color("#ff00").is_err());
    }

    #[test]
    fn manages_repository_labels() {
        let transport = Arc::new(MockTransport::new(vec![
            response(200, &format!("[{LABEL_JSON}]")),
            response(201, LABEL_JSON),
            response(200, LABEL_JSON),
            response(204, ""),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());

        let labels = client
            .list_repository_labels("owner", "repo", 1, 30)
            .unwrap();
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].name, "bug");
        assert_eq!(labels[0].color, "#ff0000");

        let payload = CreateLabelOption {
            name: "bug".to_string(),
            color: "#ff0000".to_string(),
            description: Some("Something is broken".to_string()),
            exclusive: Some(false),
            is_archived: Some(false),
        };
        let created = client.create_label("owner", "repo", &payload).unwrap();
        assert_eq!(created.id, 1);

        let edit = EditLabelOption {
            name: Some("bug".to_string()),
            color: Some("#00ff00".to_string()),
            ..Default::default()
        };
        let edited = client.edit_label("owner", "repo", 1, &edit).unwrap();
        assert_eq!(edited.color, "#ff0000");

        client.delete_label("owner", "repo", 1).unwrap();

        let requests = transport.requests.lock().unwrap();
        assert_eq!(
            requests[0].url,
            "https://codeberg.org/api/v1/repos/owner/repo/labels?page=1&limit=30"
        );
        assert_eq!(requests[1].method, Method::Post);
        assert_eq!(
            requests[1].url,
            "https://codeberg.org/api/v1/repos/owner/repo/labels"
        );
        assert_eq!(requests[2].method, Method::Patch);
        assert_eq!(
            requests[2].url,
            "https://codeberg.org/api/v1/repos/owner/repo/labels/1"
        );
        assert_eq!(requests[3].method, Method::Delete);
        assert_eq!(
            requests[3].url,
            "https://codeberg.org/api/v1/repos/owner/repo/labels/1"
        );
    }

    #[test]
    fn gets_creates_edits_and_deletes_releases() {
        let transport = Arc::new(MockTransport::new(vec![
            response(200, RELEASE_JSON),
            response(201, RELEASE_JSON),
            response(200, RELEASE_JSON),
            response(204, ""),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());

        let release = client
            .get_release_by_tag("owner", "repo", "v1.0.0")
            .unwrap();
        assert_eq!(release.id, 1);
        assert_eq!(release.tag_name, "v1.0.0");
        assert_eq!(release.assets.as_ref().unwrap().len(), 1);
        assert_eq!(release.target_commitish.as_deref(), Some("main"));

        let payload = CreateReleaseOption {
            tag_name: "v1.0.0".to_string(),
            name: Some("v1.0.0".to_string()),
            body: Some("First release".to_string()),
            draft: Some(false),
            prerelease: Some(false),
            target_commitish: Some("main".to_string()),
        };
        let created = client.create_release("owner", "repo", &payload).unwrap();
        assert_eq!(created.id, 1);

        let edit = EditReleaseOption {
            name: Some("First release".to_string()),
            ..Default::default()
        };
        let edited = client.edit_release("owner", "repo", 1, &edit).unwrap();
        assert_eq!(edited.tag_name, "v1.0.0");

        client.delete_release("owner", "repo", 1).unwrap();

        let requests = transport.requests.lock().unwrap();
        assert_eq!(
            requests[0].url,
            "https://codeberg.org/api/v1/repos/owner/repo/releases/tags/v1.0.0"
        );
        assert_eq!(requests[1].method, Method::Post);
        assert_eq!(
            requests[1].url,
            "https://codeberg.org/api/v1/repos/owner/repo/releases"
        );
        assert_eq!(requests[2].method, Method::Patch);
        assert_eq!(
            requests[2].url,
            "https://codeberg.org/api/v1/repos/owner/repo/releases/1"
        );
        assert_eq!(requests[3].method, Method::Delete);
        assert_eq!(
            requests[3].url,
            "https://codeberg.org/api/v1/repos/owner/repo/releases/1"
        );
    }

    #[test]
    fn lists_and_downloads_release_assets() {
        let transport = Arc::new(MockTransport::new(vec![
            response(200, &format!("[{RELEASE_JSON}]")),
            response(200, &format!("[{ATTACHMENT_JSON}]")),
            response(200, "binary-content"),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());

        let releases: Vec<Release> = client.list_releases("owner", "repo", 1, 30).unwrap();
        assert_eq!(releases.len(), 1);

        let attachment = client
            .list_release_assets("owner", "repo", 1)
            .unwrap()
            .remove(0);
        assert_eq!(attachment.name, "binary.zip");

        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("binary.zip");
        client
            .download_release_asset(&attachment, &destination)
            .unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"binary-content");
    }

    #[test]
    fn creates_edits_merges_and_reviews_pull_requests() {
        let transport = Arc::new(MockTransport::new(vec![
            response(201, PR_JSON),
            response(200, PR_JSON),
            response(200, ""),
            response(200, REVIEW_JSON),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let payload = CreatePullRequestOption::new("Test pull request", "main", "feature");

        let pr = client
            .create_pull_request("owner", "repo", &payload)
            .unwrap();
        assert_eq!(pr.number, 1);

        let edit = EditPullRequestOption {
            state: Some("closed".to_string()),
            ..Default::default()
        };
        let edited = client.edit_pull_request("owner", "repo", 1, &edit).unwrap();
        assert_eq!(edited.state, "open");

        let merge = MergePullRequestOption {
            do_method: "squash".to_string(),
            message: None,
            title: None,
            merge_commit_id: None,
            head_commit_id: None,
            delete_branch_after_merge: Some(true),
            force_merge: Some(false),
            merge_when_checks_succeed: Some(false),
        };
        client
            .merge_pull_request("owner", "repo", 1, &merge)
            .unwrap();

        let review = CreatePullReviewOption {
            event: "APPROVED".to_string(),
            body: Some("Looks good".to_string()),
            commit_id: Some("abc123".to_string()),
            comments: None,
        };
        let review = client
            .create_pull_review("owner", "repo", 1, &review)
            .unwrap();
        assert_eq!(review.id, 1);

        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests[0].method, Method::Post);
        assert_eq!(
            requests[0].url,
            "https://codeberg.org/api/v1/repos/owner/repo/pulls"
        );
        assert_eq!(requests[1].method, Method::Patch);
        assert_eq!(
            requests[1].url,
            "https://codeberg.org/api/v1/repos/owner/repo/pulls/1"
        );
        assert_eq!(requests[2].method, Method::Post);
        assert_eq!(
            requests[2].url,
            "https://codeberg.org/api/v1/repos/owner/repo/pulls/1/merge"
        );
        assert_eq!(requests[3].method, Method::Post);
        assert_eq!(
            requests[3].url,
            "https://codeberg.org/api/v1/repos/owner/repo/pulls/1/reviews"
        );
    }

    #[test]
    fn creates_edits_and_comments_on_issues() {
        let transport = Arc::new(MockTransport::new(vec![
            response(201, ISSUE_JSON),
            response(200, ISSUE_JSON),
            response(201, COMMENT_JSON),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let payload = CreateIssueOption {
            title: "Test issue".to_string(),
            body: Some("Issue body".to_string()),
            assignees: Some(vec!["assignee".to_string()]),
            labels: Some(vec![1]),
            milestone: Some(1),
            closed: Some(false),
        };

        let issue = client.create_issue("owner", "repo", &payload).unwrap();
        assert_eq!(issue.number, 1);

        let edit = EditIssueOption {
            state: Some("closed".to_string()),
            ..Default::default()
        };
        let edited = client.edit_issue("owner", "repo", 1, &edit).unwrap();
        assert_eq!(edited.state, "open");

        let comment = CreateIssueCommentOption {
            body: "Test comment".to_string(),
        };
        let comment = client
            .create_issue_comment("owner", "repo", 1, &comment)
            .unwrap();
        assert_eq!(comment.id, 1);

        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests[0].method, Method::Post);
        assert_eq!(
            requests[0].url,
            "https://codeberg.org/api/v1/repos/owner/repo/issues"
        );
        assert_eq!(requests[1].method, Method::Patch);
        assert_eq!(
            requests[1].url,
            "https://codeberg.org/api/v1/repos/owner/repo/issues/1"
        );
        assert_eq!(requests[2].method, Method::Post);
        assert_eq!(
            requests[2].url,
            "https://codeberg.org/api/v1/repos/owner/repo/issues/1/comments"
        );
    }

    #[test]
    fn sets_issue_labels() {
        let transport = Arc::new(MockTransport::new(vec![response(200, ISSUE_JSON)]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let payload = SetIssueLabelsOption { labels: vec![1] };

        let issue = client
            .set_issue_labels("owner", "repo", 1, &payload)
            .unwrap();
        assert_eq!(issue.number, 1);

        let request = transport.requests.lock().unwrap().remove(0);
        assert_eq!(request.method, Method::Put);
        assert_eq!(
            request.url,
            "https://codeberg.org/api/v1/repos/owner/repo/issues/1/labels"
        );
        assert!(request.body.as_deref().unwrap().contains(r#""labels":[1]"#));
    }

    #[test]
    fn creates_personal_repository() {
        let transport = Arc::new(MockTransport::new(vec![response(201, REPO_JSON)]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let payload = CreateRepoOption {
            name: "repo".to_string(),
            description: Some("Test repository".to_string()),
            private: Some(false),
            default_branch: Some("main".to_string()),
            auto_init: Some(true),
        };

        let repo = client.create_repository(None, &payload).unwrap();
        assert_eq!(repo.full_name, "owner/repo");

        let request = transport.requests.lock().unwrap().remove(0);
        assert_eq!(request.method, Method::Post);
        assert_eq!(request.url, "https://codeberg.org/api/v1/user/repos");
        assert!(
            request
                .body
                .as_deref()
                .unwrap()
                .contains(r##""name":"repo""##)
        );
    }

    #[test]
    fn creates_organization_repository() {
        let transport = Arc::new(MockTransport::new(vec![response(201, REPO_JSON)]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let payload = CreateRepoOption::new("repo");

        client.create_repository(Some("group"), &payload).unwrap();
        let request = transport.requests.lock().unwrap().remove(0);
        assert_eq!(request.method, Method::Post);
        assert_eq!(request.url, "https://codeberg.org/api/v1/orgs/group/repos");
    }

    #[test]
    fn forks_repository() {
        let transport = Arc::new(MockTransport::new(vec![response(202, REPO_JSON)]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let payload = CreateForkOption {
            name: Some("forked".to_string()),
            organization: None,
        };

        let fork = client
            .fork_repository("owner", "repo", Some(&payload))
            .unwrap();
        assert_eq!(fork.name, "repo");

        let request = transport.requests.lock().unwrap().remove(0);
        assert_eq!(request.method, Method::Post);
        assert_eq!(
            request.url,
            "https://codeberg.org/api/v1/repos/owner/repo/forks"
        );
        assert!(request.body.as_deref().unwrap().contains("forked"));
    }

    #[test]
    fn edits_and_deletes_repository() {
        let transport = Arc::new(MockTransport::new(vec![
            response(200, REPO_JSON),
            response(204, ""),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let payload = EditRepoOption {
            archived: Some(true),
            ..Default::default()
        };

        let repo = client.edit_repository("owner", "repo", &payload).unwrap();
        assert!(!repo.archived.unwrap_or(true));

        client.delete_repository("owner", "repo").unwrap();
        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests[0].method, Method::Patch);
        assert_eq!(
            requests[0].url,
            "https://codeberg.org/api/v1/repos/owner/repo"
        );
        assert_eq!(requests[1].method, Method::Delete);
        assert_eq!(
            requests[1].url,
            "https://codeberg.org/api/v1/repos/owner/repo"
        );
    }

    #[test]
    fn maps_error_statuses() {
        for (status, expected) in [
            (401, "authentication failed"),
            (403, "permission denied"),
            (404, "resource not found"),
            (429, "rate limit exceeded"),
            (422, "invalid request"),
            (500, "API returned status 500"),
        ] {
            let client = ForgejoClient::with_transport(
                auth(),
                Arc::new(MockTransport::new(vec![response(
                    status,
                    r#"{"message":"nope"}"#,
                )])),
            );
            let error = client
                .get_json::<serde_json::Value>("/user")
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected), "status {status} produced {error}");
        }
    }

    #[test]
    fn maps_rate_limit_retry_after() {
        let mut rate_limited = response(429, r#"{"message":"slow down"}"#);
        rate_limited
            .headers
            .push(("Retry-After".to_string(), "17".to_string()));
        let client =
            ForgejoClient::with_transport(auth(), Arc::new(MockTransport::new(vec![rate_limited])));

        match client.get_json::<serde_json::Value>("/user") {
            Err(ApiError::RateLimited { retry_after }) => assert_eq!(retry_after, Some(17)),
            result => panic!("unexpected result: {result:?}"),
        }
    }

    #[test]
    fn supports_hosts_with_a_path_prefix() {
        let mut auth = auth();
        auth.host = "https://forgejo.example/forge".to_string();
        let transport = Arc::new(MockTransport::new(vec![response(200, USER_JSON)]));
        let client = ForgejoClient::with_transport(auth, transport.clone());
        let _: User = client.get_json("/user").unwrap();

        let request = transport.requests.lock().unwrap().remove(0);
        assert_eq!(request.url, "https://forgejo.example/forge/api/v1/user");
    }

    #[test]
    fn paginates_until_empty_page() {
        let transport = Arc::new(MockTransport::new(vec![
            response(200, r##"[{"id":1,"name":"first","color":"#00ff00"}]"##),
            response(200, r##"[{"id":2,"name":"second","color":"#ff0000"}]"##),
            response(200, "[]"),
        ]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());

        let labels: Vec<Label> = client.get_all_pages("/repos/owner/repo/labels", 1).unwrap();
        assert_eq!(labels.len(), 2);
        assert_eq!(labels[0].name, "first");
        assert_eq!(labels[1].name, "second");

        let requests = transport.requests.lock().unwrap();
        let urls = requests
            .iter()
            .map(|request| request.url.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            urls[0],
            "https://codeberg.org/api/v1/repos/owner/repo/labels?page=1&limit=1"
        );
        assert_eq!(
            urls[1],
            "https://codeberg.org/api/v1/repos/owner/repo/labels?page=2&limit=1"
        );
        assert_eq!(
            urls[2],
            "https://codeberg.org/api/v1/repos/owner/repo/labels?page=3&limit=1"
        );
    }

    #[test]
    fn pagination_appends_to_an_existing_query() {
        let transport = Arc::new(MockTransport::new(vec![response(200, "[]")]));
        let client = ForgejoClient::with_transport(auth(), transport.clone());
        let _: Vec<serde_json::Value> = client
            .get_page("/repos/owner/repo/issues?state=open", 2, 25)
            .unwrap();

        let request = transport.requests.lock().unwrap().remove(0);
        assert_eq!(
            request.url,
            "https://codeberg.org/api/v1/repos/owner/repo/issues?state=open&page=2&limit=25"
        );
    }

    #[test]
    fn rejects_invalid_pagination_values() {
        let client = ForgejoClient::with_transport(auth(), Arc::new(MockTransport::new(vec![])));
        assert!(
            client
                .get_page::<serde_json::Value>("/user", 0, 10)
                .is_err()
        );
        assert!(client.get_page::<serde_json::Value>("/user", 1, 0).is_err());
        assert!(client.get_page::<serde_json::Value>("/user", 0, 0).is_err());
    }
}
