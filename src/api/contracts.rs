//! Contract 2 is the only supported version. Negotiating it needs no database write.
use axum::{
    Json,
    extract::Request,
    http::{HeaderMap, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse as _, Response},
};
use serde_json::json;
use silicon_commit_client::endpoints;

/// The contract this build serves.
pub(crate) const CURRENT: u16 = 2;

fn select(headers: &HeaderMap) -> Result<(), &'static str> {
    for name in ["x-commit-api-version", "x-commit-supported-versions"] {
        let mut values = headers.get_all(name).iter();
        let first = values.next();
        if values.next().is_some() {
            return Err("Provide each version header once.");
        }
        if let Some(raw) = first {
            let text = raw.to_str().map_err(|_| "Invalid version header.")?;
            let supported = if name == "x-commit-api-version" {
                text.trim() == "2"
            } else {
                text.split(',').any(|v| v.trim() == "2")
            };
            if !supported {
                return Err(
                    "This API serves contract 2 (Silicon Accounts sign-in). Contract 1 has ended; update the client to 0.5 or newer and read /v1/contracts.",
                );
            }
        }
    }
    Ok(())
}

pub(super) async fn negotiate(request: Request, next: Next) -> Response {
    if let Err(message) = select(request.headers()) {
        return (StatusCode::NOT_ACCEPTABLE,Json(json!({"error":{"code":"unsupported_contract","message":message,"hint":"Send X-Commit-API-Version: 2 once.","request_id":crate::error::request_id()},"supported_versions":[CURRENT]}))).into_response();
    }
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert("x-commit-api-version", HeaderValue::from(CURRENT));
    response
}
pub(super) async fn describe() -> Result<Json<serde_json::Value>, crate::error::AppError> {
    let versions = [
        json!({"version":1,"status":"sunset"}),
        json!({"version":2,"status":"active"}),
    ];
    Ok(Json(
        json!({"service":"silicon-commit","service_version":env!("CARGO_PKG_VERSION"),"current_contract":CURRENT,"contracts":versions,"compatibility":[{"contract":1,"clients":["0.1.x to 0.4.x (the previous sign-in system)"],"cli":"0.4.x and older","status":"ended: these clients cannot sign in any more"},{"contract":2,"clients":["0.5.x to 0.7.x (Silicon Accounts sign-in, personal accounts)"],"cli":"0.5.x to 0.7.x"}],"policy":{"breaking_changes":"new version; retain existing consumers","additive_changes":"optional fields and new endpoints","sunset":"contract 1 has ended; contract 2 is active"},"docs":format!("{}/contracts/",endpoints::docs_url())}),
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn negotiation_serves_contract_two_and_refuses_contract_one() {
        let mut h = HeaderMap::new();
        assert!(select(&h).is_ok());
        h.insert(
            "x-commit-supported-versions",
            HeaderValue::from_static("2, 1"),
        );
        assert!(select(&h).is_ok());
        h.insert("x-commit-api-version", HeaderValue::from_static("1"));
        assert!(select(&h).is_err());
        h.insert("x-commit-api-version", HeaderValue::from_static("2"));
        assert!(select(&h).is_ok());
        h.append("x-commit-api-version", HeaderValue::from_static("2"));
        assert!(select(&h).is_err());
        let mut only_old = HeaderMap::new();
        only_old.insert("x-commit-supported-versions", HeaderValue::from_static("1"));
        assert!(select(&only_old).is_err());
    }
}
