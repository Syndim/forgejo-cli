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
        let body = response
            .text()
            .map_err(|error| ApiError::Transport(error.to_string()))?;

        Ok(ApiResponse {
            status,
            headers,
            body,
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

    fn send_request(
        &self,
        method: Method,
        path: &str,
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
        let response = self.send_request(method, path, body)?;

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
    pub html_url: String,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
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
    pub created_at: String,
    pub updated_at: String,
    pub merged: Option<bool>,
    pub draft: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attachment {
    pub id: i64,
    pub name: String,
    pub size: Option<i64>,
    pub browser_download_url: String,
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
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use serde_json::json;

    struct MockTransport {
        requests: Mutex<Vec<ApiRequest>>,
        responses: Mutex<Vec<ApiResponse>>,
    }

    impl MockTransport {
        fn new(responses: Vec<ApiResponse>) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                responses: Mutex::new(responses),
            }
        }
    }

    impl HttpTransport for MockTransport {
        fn send(&self, request: ApiRequest) -> Result<ApiResponse, ApiError> {
            self.requests.lock().unwrap().push(request);
            self.responses
                .lock()
                .unwrap()
                .pop()
                .ok_or_else(|| ApiError::Transport("missing mock response".to_string()))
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
            response(200, "[]"),
            response(200, r##"[{"id":2,"name":"second","color":"#ff0000"}]"##),
            response(200, r##"[{"id":1,"name":"first","color":"#00ff00"}]"##),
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
