//! Reads what a Silicon Accounts says about itself, so that an operator only has to name its
//! backend: `<backend>/.well-known/openid-configuration` gives the token issuer and the page
//! Carbons sign in on. Signing keys come from the same backend (`/.well-known/jwks.json`).

use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;
use url::Url;

use super::{http_client, read_bounded};
use crate::config::{AccountsSettings, parse_accounts_origin};

const MAX_DOCUMENT_BYTES: usize = 256 * 1024;
/// Pauses between tries, so that starting beside Silicon Accounts does not fail at once.
const RETRY_AFTER: [Duration; 4] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

#[derive(Deserialize)]
struct Document {
    issuer: String,
    authorization_endpoint: String,
}

/// Why the address document could not be used.
#[derive(Debug, Error)]
pub enum DiscoveryError {
    /// The backend did not answer with the document.
    #[error(
        "Silicon Accounts at {backend} did not answer /.well-known/openid-configuration: {reason}. Check SILICON_ACCOUNTS_BACKEND_URL"
    )]
    Unreachable {
        /// The configured backend.
        backend: String,
        /// What happened instead.
        reason: String,
    },
    /// The document names an address Commit must not use.
    #[error("Silicon Accounts at {backend} names an unusable {field}: {reason}")]
    Unusable {
        /// The configured backend.
        backend: String,
        /// The field of the document.
        field: &'static str,
        /// Why it is refused.
        reason: String,
    },
}

/// Fills in the issuer and the pages the environment left open. Does nothing, and calls
/// nobody, when both are known (always so for the hosted Silicon Accounts).
///
/// # Errors
///
/// Returns an error when the backend does not serve a usable document after a few tries.
pub async fn complete(
    settings: &mut AccountsSettings,
    connect_timeout: Duration,
    request_timeout: Duration,
) -> Result<(), DiscoveryError> {
    complete_with(settings, connect_timeout, request_timeout, &RETRY_AFTER).await
}

async fn complete_with(
    settings: &mut AccountsSettings,
    connect_timeout: Duration,
    request_timeout: Duration,
    retry_after: &[Duration],
) -> Result<(), DiscoveryError> {
    if settings.issuer.is_some() && settings.pages_url.is_some() {
        return Ok(());
    }
    let backend = settings.backend_url.clone();
    let mut pauses = retry_after.iter();
    let document = loop {
        match fetch(&backend, connect_timeout, request_timeout).await {
            Ok(document) => break document,
            Err(reason) => match pauses.next() {
                Some(pause) => {
                    tracing::warn!(%backend, reason, "Silicon Accounts discovery failed; retrying");
                    tokio::time::sleep(*pause).await;
                }
                None => {
                    return Err(DiscoveryError::Unreachable {
                        backend: backend.to_string(),
                        reason,
                    });
                }
            },
        }
    };
    let usable = |field: &'static str, value: &str| {
        let url = parse_accounts_origin(field, value).map_err(|error| error.to_string())?;
        // An https backend never sends people, or trusts tokens, over plain http.
        if backend.scheme() == "https" && url.scheme() != "https" {
            return Err("it must use https".to_owned());
        }
        Ok(url)
    };
    let refuse = |field: &'static str, reason: String| DiscoveryError::Unusable {
        backend: backend.to_string(),
        field,
        reason,
    };
    usable("issuer", &document.issuer).map_err(|reason| refuse("issuer", reason))?;
    let mut pages = usable("authorization_endpoint", &document.authorization_endpoint)
        .map_err(|reason| refuse("authorization_endpoint", reason))?;
    let Some(prefix) = pages.path().strip_suffix("/authorize").map(str::to_owned) else {
        return Err(refuse(
            "authorization_endpoint",
            "it does not end in /authorize".to_owned(),
        ));
    };
    pages.set_path(&prefix);
    settings.issuer.get_or_insert(document.issuer);
    settings.pages_url.get_or_insert(pages);
    Ok(())
}

async fn fetch(
    backend: &Url,
    connect_timeout: Duration,
    request_timeout: Duration,
) -> Result<Document, String> {
    let mut url = backend.clone();
    url.path_segments_mut()
        .map_err(|()| "it is not an address with a path".to_owned())?
        .pop_if_empty()
        .extend([".well-known", "openid-configuration"]);
    let response = http_client(connect_timeout, request_timeout)
        .map_err(|error| error.to_string())?
        .get(url)
        .send()
        .await
        .map_err(|error| error.without_url().to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    let body = read_bounded(response, MAX_DOCUMENT_BYTES)
        .await
        .map_err(|_| "the answer was cut off or too large".to_owned())?;
    serde_json::from_slice(&body).map_err(|_| "the answer is not that document".to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    use super::*;
    use crate::config::ProofIssuers;

    fn settings(backend: &str) -> anyhow::Result<AccountsSettings> {
        Ok(AccountsSettings {
            issuer: None,
            pages_url: None,
            backend_url: Url::parse(backend)?,
            app_id: "commit".to_owned(),
            app_secret: None,
            webhook_secret: None,
            proof_issuers: ProofIssuers::default(),
        })
    }

    async fn run(settings: &mut AccountsSettings, retries: usize) -> Result<(), DiscoveryError> {
        let second = Duration::from_secs(1);
        complete_with(settings, second, second, &vec![Duration::ZERO; retries]).await
    }

    async fn serve(server: &MockServer, answer: ResponseTemplate, times: u64) {
        Mock::given(method("GET"))
            .and(path("/.well-known/openid-configuration"))
            .respond_with(answer)
            .up_to_n_times(times)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn the_backend_address_alone_gives_the_issuer_and_the_pages() -> anyhow::Result<()> {
        let server = MockServer::start().await;
        serve(&server, ResponseTemplate::new(503), 1).await;
        serve(
            &server,
            ResponseTemplate::new(200).set_body_json(json!({
                "issuer": "https://accounts.example.org",
                "authorization_endpoint": "https://sign-in.example.org/authorize",
                "token_endpoint": "https://backend.example.org/v1/oauth/token",
            })),
            1,
        )
        .await;
        let mut accounts = settings(&server.uri())?;
        run(&mut accounts, 1).await?;
        assert_eq!(
            accounts.issuer.as_deref(),
            Some("https://accounts.example.org")
        );
        assert_eq!(
            accounts.pages_url.as_ref().map(Url::as_str),
            Some("https://sign-in.example.org/")
        );
        // The backend stays the one that was configured.
        assert_eq!(accounts.backend_url, Url::parse(&server.uri())?);
        Ok(())
    }

    #[tokio::test]
    async fn known_addresses_are_kept_without_a_request() -> anyhow::Result<()> {
        let mut accounts = settings("http://127.0.0.1:9")?;
        accounts.issuer = Some("https://accounts.example.org".to_owned());
        accounts.pages_url = Some(Url::parse("https://accounts.example.org")?);
        run(&mut accounts, 0).await?;
        assert_eq!(
            accounts.issuer.as_deref(),
            Some("https://accounts.example.org")
        );
        Ok(())
    }

    #[tokio::test]
    async fn unusable_answers_stop_the_start() -> anyhow::Result<()> {
        for (issuer, page) in [
            (
                "http://accounts.example.org",
                "https://a.example.org/authorize",
            ),
            ("https://a.example.org", "http://a.example.org/authorize"),
            ("https://a.example.org", "https://a.example.org/elsewhere"),
            ("not an address", "https://a.example.org/authorize"),
        ] {
            let server = MockServer::start().await;
            serve(
                &server,
                ResponseTemplate::new(200)
                    .set_body_json(json!({"issuer": issuer, "authorization_endpoint": page})),
                1,
            )
            .await;
            let mut accounts = settings(&server.uri())?;
            let result = run(&mut accounts, 0).await;
            assert!(
                matches!(result, Err(DiscoveryError::Unusable { .. })),
                "{issuer} {page}"
            );
            assert!(accounts.issuer.is_none() && accounts.pages_url.is_none());
        }
        let server = MockServer::start().await;
        serve(
            &server,
            ResponseTemplate::new(200).set_body_string("<html>"),
            1,
        )
        .await;
        let result = run(&mut settings(&server.uri())?, 0).await;
        assert!(matches!(result, Err(DiscoveryError::Unreachable { .. })));
        Ok(())
    }
}
