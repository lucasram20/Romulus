//! The HTTP plumbing every forge and issue-tracker adapter shares.

use std::fmt;
use std::time::Duration;

use serde::de::DeserializeOwned;

use crate::error::ForgeError;

/// How an adapter proves who it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AuthScheme {
    /// `Authorization: Bearer <token>`
    #[default]
    Bearer,
    /// `Authorization: token <token>`, as GitHub's REST API documents.
    Token,
    /// `Authorization: <token>` with no scheme, as Linear's API keys expect.
    Raw,
    /// `PRIVATE-TOKEN: <token>`, as GitLab expects.
    PrivateToken,
    /// HTTP Basic with the configured username, as Bitbucket and Jira Cloud expect.
    Basic,
}

/// What an adapter needs to reach one host.
#[derive(Clone)]
pub struct ForgeConfig {
    pub base_url: url::Url,
    pub token: Option<String>,
    /// Only read by [`AuthScheme::Basic`].
    pub username: Option<String>,
    pub auth_scheme: AuthScheme,
    pub user_agent: String,
    pub timeout: Duration,
}

impl fmt::Debug for ForgeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForgeConfig")
            .field("base_url", &self.base_url)
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .field("username", &self.username)
            .field("auth_scheme", &self.auth_scheme)
            .field("user_agent", &self.user_agent)
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl ForgeConfig {
    /// Builds a configuration for `base_url`, refusing anything that is not an absolute URL.
    pub fn new(
        provider: &'static str,
        base_url: &str,
        auth_scheme: AuthScheme,
    ) -> Result<Self, ForgeError> {
        let parsed = url::Url::parse(base_url).map_err(|error| ForgeError::InvalidBaseUrl {
            provider,
            base_url: base_url.to_owned(),
            detail: error.to_string(),
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ForgeError::InvalidBaseUrl {
                provider,
                base_url: base_url.to_owned(),
                detail: "the scheme must be http or https".to_owned(),
            });
        }
        Ok(Self {
            base_url: parsed,
            token: None,
            username: None,
            auth_scheme,
            user_agent: format!("romulus-vcs/{}", env!("CARGO_PKG_VERSION")),
            timeout: Duration::from_secs(30),
        })
    }

    /// Sets the credential the adapter sends.
    #[must_use]
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    /// Sets the username [`AuthScheme::Basic`] sends alongside the token.
    #[must_use]
    pub fn with_username(mut self, username: impl Into<String>) -> Self {
        self.username = Some(username.into());
        self
    }

    /// Replaces the per-request time limit.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

/// One provider's authenticated HTTP client.
#[derive(Debug, Clone)]
pub struct HttpClient {
    provider: &'static str,
    config: ForgeConfig,
    client: reqwest::Client,
}

impl HttpClient {
    /// Builds a client for `provider`.
    pub fn new(provider: &'static str, config: ForgeConfig) -> Result<Self, ForgeError> {
        let client = reqwest::Client::builder()
            .user_agent(config.user_agent.clone())
            .timeout(config.timeout)
            .build()
            .map_err(|source| ForgeError::Transport {
                provider,
                operation: "build_client",
                source,
            })?;
        Ok(Self {
            provider,
            config,
            client,
        })
    }

    /// The provider name this client reports.
    pub fn provider(&self) -> &'static str {
        self.provider
    }

    /// The configuration this client was built from.
    pub fn config(&self) -> &ForgeConfig {
        &self.config
    }

    /// The configured base URL.
    pub fn base_url(&self) -> &url::Url {
        &self.config.base_url
    }

    /// Joins `path` onto the base URL, keeping any base path the host needs.
    pub fn endpoint(&self, path: &str) -> Result<url::Url, ForgeError> {
        let mut url = self.config.base_url.clone();
        let base_path = url.path().trim_end_matches('/').to_owned();
        let joined = format!("{}/{}", base_path, path.trim_start_matches('/'));
        url.set_path(&joined);
        url.set_query(None);
        url.set_fragment(None);
        Ok(url)
    }

    /// Starts a request against `path`, with this provider's credentials attached.
    pub fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, ForgeError> {
        let url = self.endpoint(path)?;
        let builder = self.client.request(method, url);
        Ok(self.authorize(builder))
    }

    /// A GET against `path`.
    pub fn get(&self, path: &str) -> Result<reqwest::RequestBuilder, ForgeError> {
        self.request(reqwest::Method::GET, path)
    }

    /// A POST against `path`.
    pub fn post(&self, path: &str) -> Result<reqwest::RequestBuilder, ForgeError> {
        self.request(reqwest::Method::POST, path)
    }

    /// Attaches the configured credentials.
    fn authorize(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let Some(token) = self.config.token.as_deref() else {
            return builder;
        };
        match self.config.auth_scheme {
            AuthScheme::Bearer => builder.bearer_auth(token),
            AuthScheme::Token => {
                builder.header(reqwest::header::AUTHORIZATION, format!("token {token}"))
            }
            AuthScheme::Raw => builder.header(reqwest::header::AUTHORIZATION, token),
            AuthScheme::PrivateToken => builder.header("PRIVATE-TOKEN", token),
            AuthScheme::Basic => builder.basic_auth(
                self.config.username.as_deref().unwrap_or_default(),
                Some(token),
            ),
        }
    }

    /// Sends the request and decodes a JSON body.
    pub async fn json<T: DeserializeOwned>(
        &self,
        operation: &'static str,
        request: reqwest::RequestBuilder,
    ) -> Result<T, ForgeError> {
        let response = self.execute(operation, request).await?;
        response
            .json::<T>()
            .await
            .map_err(|error| ForgeError::Decode {
                provider: self.provider,
                operation,
                detail: error.to_string(),
            })
    }

    /// Sends the request and decodes an optional JSON body, for 204 responses.
    pub async fn json_or_default<T: DeserializeOwned + Default>(
        &self,
        operation: &'static str,
        request: reqwest::RequestBuilder,
    ) -> Result<T, ForgeError> {
        let response = self.execute(operation, request).await?;
        if response.status() == reqwest::StatusCode::NO_CONTENT {
            return Ok(T::default());
        }
        let body = response.text().await.map_err(|error| ForgeError::Decode {
            provider: self.provider,
            operation,
            detail: error.to_string(),
        })?;
        if body.trim().is_empty() {
            return Ok(T::default());
        }
        serde_json::from_str(&body).map_err(|error| ForgeError::Decode {
            provider: self.provider,
            operation,
            detail: error.to_string(),
        })
    }

    /// Sends the request and drops the body.
    pub async fn empty(
        &self,
        operation: &'static str,
        request: reqwest::RequestBuilder,
    ) -> Result<(), ForgeError> {
        self.execute(operation, request).await?;
        Ok(())
    }

    /// Sends the request and returns the body as text.
    pub async fn text(
        &self,
        operation: &'static str,
        request: reqwest::RequestBuilder,
    ) -> Result<String, ForgeError> {
        let response = self.execute(operation, request).await?;
        response
            .text()
            .await
            .map_err(|error| ForgeError::Transport {
                provider: self.provider,
                operation,
                source: error,
            })
    }

    async fn execute(
        &self,
        operation: &'static str,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, ForgeError> {
        let response = request
            .send()
            .await
            .map_err(|source| ForgeError::Transport {
                provider: self.provider,
                operation,
                source,
            })?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let body = response.text().await.unwrap_or_default();
        Err(ForgeError::Status {
            provider: self.provider,
            operation,
            status: status.as_u16(),
            message: summarize_error_body(&body),
        })
    }
}

/// Reduces a host's error body to the sentence a person needs.
fn summarize_error_body(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return "the host returned no message".to_owned();
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        for key in ["message", "error_description", "error", "detail", "title"] {
            if let Some(text) = value.get(key).and_then(serde_json::Value::as_str)
                && !text.trim().is_empty()
            {
                return text.trim().to_owned();
            }
        }
        if let Some(errors) = value.get("errors").and_then(serde_json::Value::as_array) {
            let joined = errors
                .iter()
                .filter_map(serde_json::Value::as_str)
                .collect::<Vec<_>>()
                .join("; ");
            if !joined.trim().is_empty() {
                return joined;
            }
        }
    }
    let mut end = trimmed.len().min(400);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    trimmed[..end].to_owned()
}
