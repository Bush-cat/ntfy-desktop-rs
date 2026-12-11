//! HTTP clients with per-base-URL TLS configuration. Ported from `util/HttpUtil.kt`.

use crate::db::{CustomHeader, User};
use crate::repository::Repository;
use base64::Engine;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::time::Duration;

pub fn user_agent() -> String {
    format!(
        "ntfy/{} (ntfy-desktop-rs; Linux; {})",
        crate::util::VERSION,
        std::env::consts::ARCH
    )
}

fn base_builder(repository: &Repository, base_url: &str) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(user_agent())
        .tls_backend_preconfigured(crate::certs::tls_config(repository, base_url))
}

/// Client for regular API calls (auth, poll, etc.)
pub fn default_client(repository: &Repository, base_url: &str) -> reqwest::Client {
    base_builder(repository, base_url)
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(15))
        .build()
        .expect("failed to build HTTP client")
}

/// Client with a 5 minute call timeout, for uploads and downloads.
pub fn long_call_client(repository: &Repository, base_url: &str) -> reqwest::Client {
    base_builder(repository, base_url)
        .timeout(Duration::from_secs(300))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(15))
        .build()
        .expect("failed to build HTTP client")
}

/// Client for long-polling JSON stream subscriptions.
pub fn subscriber_client(repository: &Repository, base_url: &str) -> reqwest::Client {
    base_builder(repository, base_url)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(77)) // Long enough for server keepalives
        .build()
        .expect("failed to build HTTP client")
}

pub fn basic_auth(user: &User) -> String {
    let creds = format!("{}:{}", user.username, user.password);
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(creds.as_bytes())
    )
}

/// Auth and custom headers for a request.
pub fn request_headers(user: Option<&User>, custom_headers: &[CustomHeader]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Some(u) = user
        && let Ok(v) = HeaderValue::from_str(&basic_auth(u))
    {
        headers.insert(reqwest::header::AUTHORIZATION, v);
    }
    for h in custom_headers {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(h.name.as_bytes()),
            HeaderValue::from_str(&h.value),
        ) {
            headers.append(name, value);
        }
    }
    headers
}
