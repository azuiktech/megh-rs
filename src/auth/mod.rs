//! Authentication and PBAC permission primitives.

pub mod access_token;
pub mod audit;
pub mod authorizer;
pub mod db;
pub mod entity;
pub mod grant;
pub mod oauth;
pub mod user;

pub use access_token::AccessToken;
pub use authorizer::authorizer;
pub use authorizer::{request_action, request_grant, request_grants};
pub use grant::Grant;
pub use oauth::oauth_http_client;
pub use oauth::{
    AuthUrlOptions, BasicClient, BasicTokenResponse, BasicTokenType, CsrfToken, OAuthError,
    OAuthFlowMode, OAuthProviderConfig, OAuthUserInfo, PkceCodeChallenge, PkceCodeVerifier,
    ProviderClient, RedirectUrl, Scope, TokenResponse, build_authorization_url,
};
pub use user::{UpsertUserInput, User};

pub use user::{PasswordError, Registered, UserRepo};

pub mod http;

pub mod client_credentials;
pub mod token;

pub mod crud;
pub mod filter;
pub mod openapi;
pub mod rest;

pub use token::{JWT_COOKIE, JwtSession, TokenError, csrf_unless_bearer, jwt_session};

pub use http::{AuthMeResponse, AuthUser, FromRef, MeghAuthState, auth_router};
