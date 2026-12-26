//! Fixed-origin clients for Organizations app sessions and scoped Contacts proofs.
use super::{ClientBuildError, http_client, in_flight::InFlight, read_bounded};
use crate::error::AppError;
use reqwest::{Client, Method};
use secrecy::{ExposeSecret as _, SecretString};
use serde::Deserialize;
use serde_json::Value;
use silicon_commit_client::endpoints;
use std::{sync::Arc, time::Duration};
use url::Url;

#[derive(Clone)]
pub(crate) struct Collaboration {
    http: Client,
    contacts: Url,
    organizations: Url,
    asking: Arc<InFlight<Result<OrganizationContext, Failure>>>,
}

/// Why Organizations gave no usable answer.
#[derive(Clone, Copy)]
enum Failure {
    Unavailable,
    Unusable,
}
impl From<Failure> for AppError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Unavailable => Self::ProviderUnavailable,
            Failure::Unusable => Self::BadGateway,
        }
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct OrganizationContext {
    pub account_uuid: String,
    pub groups: Vec<String>,
    pub share_targets: Vec<ShareTarget>,
    pub organizations: Vec<Value>,
}
#[derive(Clone, Deserialize, serde::Serialize)]
pub(crate) struct ShareTarget {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    pub name: String,
    pub org_id: String,
}

fn origin(input: &str) -> Result<Url, ClientBuildError> {
    let url = Url::parse(input).map_err(|_| ClientBuildError::InvalidEndpoint)?;
    if url.path() != "/"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https"
            || url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")))
    {
        return Err(ClientBuildError::InvalidEndpoint);
    }
    Ok(url)
}

impl Collaboration {
    pub fn new() -> Result<Self, ClientBuildError> {
        let address = |name: &str, default: &str| {
            endpoints::from_env(name).unwrap_or_else(|| default.to_owned())
        };
        Self::from_origins(
            &address(
                endpoints::CONTACTS_BACKEND_ENV,
                endpoints::CONTACTS_BACKEND_URL,
            ),
            &address(
                endpoints::ORGANIZATIONS_BACKEND_ENV,
                endpoints::ORGANIZATIONS_BACKEND_URL,
            ),
        )
    }
    pub(crate) fn from_origins(
        contacts: &str,
        organizations: &str,
    ) -> Result<Self, ClientBuildError> {
        Ok(Self {
            http: http_client(Duration::from_secs(3), Duration::from_secs(12))?,
            contacts: origin(contacts)?,
            organizations: origin(organizations)?,
            asking: Arc::default(),
        })
    }
    /// The caller's organizations and teams as they are now. With `shares`, reads that ask at the
    /// same time for the same sign-in ask once.
    pub async fn organizations(
        &self,
        app: &str,
        token: &SecretString,
        account: &str,
        shares: bool,
    ) -> Result<OrganizationContext, AppError> {
        let mut url = self.organizations.clone();
        url.path_segments_mut()
            .map_err(|()| AppError::BadGateway)?
            .extend(["v1", "integrations", app, "me"]);
        let request = self.http.get(url).bearer_auth(token.expose_secret());
        let question = async move {
            let res = request.send().await.map_err(|_| Failure::Unavailable)?;
            if !res.status().is_success() {
                return Err(Failure::Unavailable);
            }
            let bytes = read_bounded(res, 2 * 1024 * 1024)
                .await
                .map_err(|_| Failure::Unusable)?;
            serde_json::from_slice(&bytes).map_err(|_| Failure::Unusable)
        };
        let ctx: OrganizationContext = if shares {
            self.asking.ask(token.expose_secret(), question).await?
        } else {
            question.await?
        };
        if ctx.account_uuid != account {
            return Err(AppError::BadGateway);
        }
        Ok(ctx)
    }
    pub async fn contacts(
        &self,
        proof: &str,
        method: Method,
        path: &[&str],
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Vec<u8>, AppError> {
        let mut url = self.contacts.clone();
        url.path_segments_mut()
            .map_err(|()| AppError::BadGateway)?
            .push("v1")
            .extend(path.iter().copied());
        let mut req = self
            .http
            .request(method, url)
            .header("authorization", format!("Proof {proof}"))
            .query(query);
        if let Some(body) = body {
            req = req.json(body);
        }
        let res = req
            .send()
            .await
            .map_err(|_| AppError::ProviderUnavailable)?;
        let status = res.status();
        let bytes = read_bounded(res, 5 * 1024 * 1024)
            .await
            .map_err(|_| AppError::BadGateway)?;
        if status.is_success() {
            return Ok(bytes);
        }
        let msg = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| v["error"]["message"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "Silicon Contacts refused this request.".to_owned());
        Err(match status.as_u16() {
            401 | 403 => AppError::Denied {
                code: "contacts_access_denied".into(),
                message: msg,
            },
            404 => AppError::NotFound,
            409 => AppError::Conflict {
                code: "contact_conflict".into(),
            },
            400 | 422 => AppError::Validation {
                details: serde_json::json!({"contact":msg}),
            },
            429 => AppError::RateLimited {
                retry_after_seconds: 5,
            },
            _ => AppError::ProviderUnavailable,
        })
    }
    pub async fn contacts_json(
        &self,
        proof: &str,
        method: Method,
        path: &[&str],
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Value, AppError> {
        let bytes = self.contacts(proof, method, path, query, body).await?;
        serde_json::from_slice(&bytes).map_err(|_| AppError::BadGateway)
    }
}
