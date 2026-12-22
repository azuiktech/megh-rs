//! OAuth 2.0 integration leveraging the standard `oauth2` crate.

use serde::{Deserialize, Serialize};
use thiserror::Error;

// Re-export standard oauth2 types so consumers don't need to depend on oauth2 directly.
pub use oauth2::basic::{BasicClient, BasicTokenResponse, BasicTokenType};
pub use oauth2::url::{self, Url};
pub use oauth2::{
    AccessToken, AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, RefreshToken, Scope, TokenResponse, TokenUrl,
};
use oauth2::{EndpointMaybeSet, EndpointNotSet, EndpointSet, RevocationUrl};

/// The answer of one `oauth2` token request, once it arrives.
type OauthResponse = std::pin::Pin<
    Box<
        dyn Future<Output = Result<oauth2::HttpResponse, oauth2::HttpClientError<reqwest::Error>>>
            + Send
            + Sync,
    >,
>;

/// Lets a caller-configured `reqwest` client perform `oauth2` token requests.
/// The client must not follow redirects (`redirect::Policy::none()`), as the `oauth2` crate requires.
pub fn oauth_http_client(client: reqwest::Client) -> impl Fn(oauth2::HttpRequest) -> OauthResponse {
    move |request| {
        let client = client.clone();
        Box::pin(async move {
            let response = client
                .execute(request.try_into().map_err(Box::new)?)
                .await
                .map_err(Box::new)?;
            let mut builder = oauth2::http::Response::builder()
                .status(response.status())
                .version(response.version());
            for (name, value) in response.headers() {
                builder = builder.header(name, value);
            }
            builder
                .body(response.bytes().await.map_err(Box::new)?.to_vec())
                .map_err(oauth2::HttpClientError::Http)
        })
    }
}

/// A client with the authorization and token endpoints configured, as built by `OAuthProviderConfig::build_client`.
pub type ProviderClient =
    BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointMaybeSet, EndpointSet>;

/// OAuth specific error variants.
#[derive(Debug, Error)]
pub enum OAuthError {
    #[error("Failed to parse URL: {0}")]
    UrlParse(#[from] oauth2::url::ParseError),

    #[error("HTTP transport error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("OAuth token exchange error: {0}")]
    TokenExchange(String),

    #[error("Missing token or user information in response: {0}")]
    InvalidResponse(String),
}

/// Supported OAuth authorization flow modes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum OAuthFlowMode {
    /// Standard Web server-side redirect flow with a hosted backend callback URL.
    WebRedirect { redirect_uri: String },
    /// Desktop or CLI loopback redirect flow (e.g. `http://127.0.0.1:8080/callback`).
    DesktopLoopback { redirect_uri: String },
    /// Native or desktop app custom URI scheme (e.g. `kyrios://oauth/callback`).
    CustomScheme { redirect_uri: String },
}

impl OAuthFlowMode {
    pub fn redirect_uri(&self) -> &str {
        match self {
            OAuthFlowMode::WebRedirect { redirect_uri } => redirect_uri,
            OAuthFlowMode::DesktopLoopback { redirect_uri } => redirect_uri,
            OAuthFlowMode::CustomScheme { redirect_uri } => redirect_uri,
        }
    }

    pub fn to_redirect_url(&self) -> Result<RedirectUrl, OAuthError> {
        RedirectUrl::new(self.redirect_uri().to_string()).map_err(OAuthError::UrlParse)
    }
}

/// OAuth 2.0 provider configuration (e.g. Google, GitHub, Apple, HubSpot).
#[derive(Clone, Deserialize, PartialEq, Eq)]
pub struct OAuthProviderConfig {
    pub provider_id: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub auth_url: String,
    pub token_url: String,
    pub userinfo_url: Option<String>,
    pub default_scopes: Vec<String>,
    pub redirect_url: Option<String>,
    /// Where a token is revoked (RFC 7009); without it nothing is revoked at the provider.
    pub revoke_url: Option<String>,
}

impl std::fmt::Debug for OAuthProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthProviderConfig")
            .field("provider_id", &self.provider_id)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "[redacted]"),
            )
            .field("auth_url", &self.auth_url)
            .field("token_url", &self.token_url)
            .field("userinfo_url", &self.userinfo_url)
            .field("default_scopes", &self.default_scopes)
            .field("redirect_url", &self.redirect_url)
            .field("revoke_url", &self.revoke_url)
            .finish()
    }
}

impl OAuthProviderConfig {
    /// Factory for standard Google OAuth 2.0 / OIDC provider.
    pub fn google(client_id: impl Into<String>, client_secret: Option<String>) -> Self {
        Self {
            provider_id: "google".to_string(),
            client_id: client_id.into(),
            client_secret,
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth".to_string(),
            token_url: "https://oauth2.googleapis.com/token".to_string(),
            userinfo_url: Some("https://openidconnect.googleapis.com/v1/userinfo".to_string()),
            default_scopes: vec![
                "openid".to_string(),
                "https://www.googleapis.com/auth/userinfo.email".to_string(),
                "https://www.googleapis.com/auth/userinfo.profile".to_string(),
            ],
            redirect_url: None,
            revoke_url: Some("https://oauth2.googleapis.com/revoke".to_string()),
        }
    }

    pub fn with_redirect_url(mut self, redirect_url: impl Into<String>) -> Self {
        self.redirect_url = Some(redirect_url.into());
        self
    }

    /// Builds a standard `oauth2` client from this configuration.
    pub fn build_client(
        &self,
        redirect_url: Option<RedirectUrl>,
    ) -> Result<ProviderClient, OAuthError> {
        let client = BasicClient::new(ClientId::new(self.client_id.clone()))
            .set_auth_uri(AuthUrl::new(self.auth_url.clone())?)
            .set_token_uri(TokenUrl::new(self.token_url.clone())?)
            .set_revocation_url_option(
                self.revoke_url
                    .clone()
                    .map(RevocationUrl::new)
                    .transpose()?,
            );
        let client = match self.client_secret.clone() {
            Some(secret) => client.set_client_secret(ClientSecret::new(secret)),
            None => client,
        };
        Ok(match redirect_url {
            Some(redirect) => client.set_redirect_uri(redirect),
            None => client,
        })
    }
}

/// Options when building an OAuth authorization URL using the library.
#[derive(Debug, Clone, Default)]
pub struct AuthUrlOptions<'a> {
    /// Requested scopes (e.g. `openid`, `email`, or calendar/gmail scopes).
    pub scopes: &'a [&'a str],
    /// Optional PKCE challenge (recommended for desktop/native clients).
    pub pkce: Option<&'a PkceCodeChallenge>,
    /// Request offline access (refresh token) when true (`access_type=offline`).
    pub offline_access: bool,
    /// Enable incremental authorization where supported (e.g. Google `include_granted_scopes=true`).
    pub incremental: bool,
    /// Prompt behavior (e.g. `consent`, `select_account`).
    pub prompt: Option<&'a str>,
}

/// Builds an authorization URL for a configured client.
pub fn build_authorization_url(
    client: &ProviderClient,
    csrf_token: CsrfToken,
    opts: AuthUrlOptions,
) -> Url {
    let mut builder = client.authorize_url(|| csrf_token);

    for scope in opts.scopes {
        builder = builder.add_scope(Scope::new(scope.to_string()));
    }

    if let Some(pkce) = opts.pkce {
        builder = builder.set_pkce_challenge(pkce.clone());
    }

    if opts.offline_access {
        builder = builder.add_extra_param("access_type", "offline");
    }

    if opts.incremental {
        builder = builder.add_extra_param("include_granted_scopes", "true");
    }

    if let Some(prompt) = opts.prompt {
        builder = builder.add_extra_param("prompt", prompt);
    }

    let (url, _) = builder.url();
    url
}

/// Normalized user profile information retrieved from identity providers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OAuthUserInfo {
    pub subject: String,
    pub email: String,
    pub email_verified: Option<bool>,
    pub name: Option<String>,
    pub picture: Option<String>,
}

/// Fetches user profile information from the provider's userinfo endpoint.
pub async fn fetch_user_info(
    http_client: &reqwest::Client,
    userinfo_url: &str,
    access_token: &str,
) -> Result<OAuthUserInfo, OAuthError> {
    let resp = http_client
        .get(userinfo_url)
        .bearer_auth(access_token)
        .send()
        .await?;

    if !resp.status().is_success() {
        let error_body = resp.text().await.unwrap_or_default();
        return Err(OAuthError::InvalidResponse(error_body));
    }

    #[derive(Deserialize)]
    struct StandardUserInfo {
        sub: Option<String>,
        id: Option<String>,
        email: Option<String>,
        email_verified: Option<bool>,
        name: Option<String>,
        picture: Option<String>,
        avatar_url: Option<String>,
    }

    let raw = resp.json::<StandardUserInfo>().await?;
    let subject = raw
        .sub
        .or(raw.id)
        .ok_or_else(|| OAuthError::InvalidResponse("missing subject/id in userinfo".to_string()))?;
    let email = raw
        .email
        .ok_or_else(|| OAuthError::InvalidResponse("missing email in userinfo".to_string()))?;

    Ok(OAuthUserInfo {
        subject,
        email,
        email_verified: raw.email_verified,
        name: raw.name,
        picture: raw.picture.or(raw.avatar_url),
    })
}
