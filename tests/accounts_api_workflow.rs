//! Real HTTP routing and PostgreSQL workflows authenticated by Silicon Accounts.
//!
//! A local Silicon Accounts double serves the JWKS, userinfo, account lookups, token
//! introspection and proof verification; access tokens are `EdDSA` JWTs signed here.

mod common;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Context as _, ensure};
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signer as _, SigningKey};
use secrecy::SecretString;
use serde_json::{Value, json};
use silicon_accounts_client::sign_webhook;
use silicon_commit::{
    api::{self, AppState},
    application::{
        accounts::AccountService, notifications::NotificationSettingsService,
        ports::IdentityProvider, projects::ProjectService, todos::TodoService,
    },
    config::{AccountsSettings, ProofIssuers, ServerSettings},
    domain::DomainLimits,
    infrastructure::clients::accounts::AccountsIdentity,
};
use sqlx::PgPool;
use time::OffsetDateTime;
use tower::ServiceExt as _;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_string_contains, header, method, path},
};

use common::{AUDIT_RETENTION, IDEMPOTENCY_TTL, TOMBSTONE_RETENTION, new_uuid, test_pool};

const ISSUER: &str = "https://accounts.test";
const APP_SECRET: &str = "commit-test-app-secret";
const WEBHOOK_SECRET: &str = "whsec_commit_test_secret";

/// One account as the Silicon Accounts double knows it.
#[derive(Clone)]
struct Account {
    uuid: String,
    id: String,
    kind: &'static str,
    custodian: Option<(String, String)>,
    email: Option<String>,
}

impl Account {
    fn carbon(label: &str) -> Self {
        Self {
            uuid: uuid::Uuid::new_v4().to_string(),
            id: format!("c:{label}-{}", new_uuid()[..6].to_ascii_lowercase()),
            kind: "carbon",
            custodian: None,
            email: Some(format!("{label}@example.test")),
        }
    }

    fn silicon(label: &str, custodian: &Self) -> Self {
        Self {
            uuid: uuid::Uuid::new_v4().to_string(),
            id: format!("si:{label}-{}", new_uuid()[..6].to_ascii_lowercase()),
            kind: "silicon",
            custodian: Some((custodian.uuid.clone(), custodian.id.clone())),
            email: None,
        }
    }

    fn custodian_json(&self) -> Value {
        self.custodian.as_ref().map_or(
            Value::Null,
            |(uuid, id)| json!({"uuid": uuid, "id": id, "kind": "carbon"}),
        )
    }

    /// `GET /v1/accounts/{uuid}` and `/v1/accounts/by-id/{id}`.
    fn summary(&self) -> Value {
        json!({
            "uuid": self.uuid, "kind": self.kind, "id": self.id, "display_name": self.id,
            "pfp_url": "", "status": "active", "custodian": self.custodian_json(),
        })
    }

    /// `GET /v1/userinfo` (the account as Commit may see it).
    fn app_view(&self) -> Value {
        let mut view = json!({
            "uuid": self.uuid, "membership_id": format!("commit:{}", self.uuid), "kind": self.kind,
            "id": self.id, "display_name": self.id, "pfp_url": "", "version": 1,
            "custodian": self.custodian_json(),
        });
        if let (Some(email), Value::Object(fields)) = (&self.email, &mut view) {
            fields.insert("email".to_owned(), json!(email));
            fields.insert("email_verified".to_owned(), json!(true));
        }
        view
    }
}

fn signing_key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn jwk(kid: &str, key: &SigningKey) -> Value {
    json!({
        "kty": "OKP", "crv": "Ed25519", "kid": kid, "use": "sig", "alg": "EdDSA",
        "x": URL_SAFE_NO_PAD.encode(key.verifying_key().to_bytes()),
    })
}

/// Signs a compact `EdDSA` JWT exactly like Silicon Accounts does.
fn mint(key: &SigningKey, kid: &str, claims: &Value) -> String {
    let header =
        URL_SAFE_NO_PAD.encode(json!({"alg": "EdDSA", "typ": "JWT", "kid": kid}).to_string());
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    let input = format!("{header}.{payload}");
    let signature = URL_SAFE_NO_PAD.encode(key.sign(input.as_bytes()).to_bytes());
    format!("{input}.{signature}")
}

fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

fn claims(account: &Account) -> Value {
    json!({
        "iss": ISSUER, "sub": account.uuid, "aud": "commit", "exp": now() + 600, "iat": now() - 5,
        "kind": account.kind, "id": account.id, "mid": format!("commit:{}", account.uuid),
        "fid": format!("fam-{}", account.uuid), "scope": "profile email",
    })
}

// Accounts returns the subject and expiry, both needed by the sign-out listener.
fn introspection_answer(request: &wiremock::Request) -> Value {
    let token = url::form_urlencoded::parse(&request.body)
        .find(|(key, _)| key == "token")
        .map_or_default(|(_, value)| value);
    let payload = token.split('.').nth(1).unwrap_or_default();
    let mut answer: Value = URL_SAFE_NO_PAD
        .decode(payload)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    answer["active"] = json!(true);
    answer["client_id"] = json!("commit");
    answer["token_type"] = json!("access_token");
    answer
}

/// The Silicon Accounts double and the keys it publishes.
struct Accounts {
    server: MockServer,
    key: SigningKey,
}

impl Accounts {
    async fn start(accounts: &[&Account]) -> Self {
        let server = MockServer::start().await;
        let key = signing_key(7);
        // The issuer comes with the keys, from what the backend says about itself.
        Mock::given(method("GET"))
            .and(path("/.well-known/openid-configuration"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issuer": ISSUER, "authorization_endpoint": format!("{ISSUER}/authorize"),
                "token_endpoint": format!("{}/v1/oauth/token", server.uri()),
                "jwks_uri": format!("{}/.well-known/jwks.json", server.uri()),
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/.well-known/jwks.json"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"keys": [jwk("k1", &key)]})),
            )
            .mount(&server)
            .await;
        for account in accounts {
            Mock::given(method("GET"))
                .and(path(format!("/v1/accounts/{}", account.uuid)))
                .and(header("authorization", basic()))
                .respond_with(ResponseTemplate::new(200).set_body_json(account.summary()))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/v1/accounts/by-id/{}", account.id)))
                .and(header("authorization", basic()))
                .respond_with(ResponseTemplate::new(200).set_body_json(account.summary()))
                .mount(&server)
                .await;
        }
        // Locally signed fixtures represent active Commit access tokens unless the test overrides the live response.
        Mock::given(method("POST"))
            .and(path("/v1/oauth/introspect"))
            .and(header("authorization", basic()))
            .respond_with(|req: &wiremock::Request| {
                ResponseTemplate::new(200).set_body_json(introspection_answer(req))
            })
            .with_priority(50)
            .mount(&server)
            .await;
        // Unknown accounts.
        Mock::given(method("GET"))
            .and(wiremock::matchers::path_regex("^/v1/accounts/.*"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "error": {"code": "account_not_found", "message": "No account has this id."}
            })))
            .with_priority(10)
            .mount(&server)
            .await;
        Self { server, key }
    }

    fn token(&self, account: &Account) -> String {
        mint(&self.key, "k1", &claims(account))
    }

    fn token_with(&self, account: &Account, change: impl FnOnce(&mut Value)) -> String {
        let mut claims = claims(account);
        change(&mut claims);
        mint(&self.key, "k1", &claims)
    }

    /// `GET /v1/userinfo` answers for this token with the account (and its shared email).
    async fn userinfo(&self, token: &str, account: &Account) {
        Mock::given(method("GET"))
            .and(path("/v1/userinfo"))
            .and(header("authorization", format!("Bearer {token}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(account.app_view()))
            .with_priority(1)
            .mount(&self.server)
            .await;
    }

    /// `POST /v1/oauth/introspect` says whether this token is active.
    async fn introspection(&self, token: &str, active: bool) {
        Mock::given(method("POST"))
            .and(path("/v1/oauth/introspect"))
            .and(header("authorization", basic()))
            .and(body_string_contains(token))
            .respond_with(move |req: &wiremock::Request| {
                let mut answer = introspection_answer(req);
                answer["active"] = json!(active);
                ResponseTemplate::new(200).set_body_json(answer)
            })
            .mount(&self.server)
            .await;
    }

    /// `POST /v1/proofs/verify` answers `answer` for this proof token, at most `calls` times.
    async fn proof(&self, token: &str, answer: Value, calls: u64) {
        Mock::given(method("POST"))
            .and(path("/v1/proofs/verify"))
            .and(header("authorization", basic()))
            .and(body_string_contains(token))
            .respond_with(ResponseTemplate::new(200).set_body_json(answer))
            .expect(0..=calls)
            .mount(&self.server)
            .await;
    }
}

fn basic() -> String {
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("commit:{APP_SECRET}"))
    )
}

fn valid_proof(issuer: &str, receiver: &str, user: &Account, scopes: &[&str]) -> Value {
    json!({
        "valid": true, "proof_id": format!("prf_{}", new_uuid()), "kind": "user_verification",
        "expires_at": (OffsetDateTime::now_utc() + time::Duration::minutes(5))
            .format(&time::format_description::well_known::Rfc3339).unwrap_or_default(),
        "issuing_app": {"app_id": issuer, "name": issuer},
        "receiving_app": {"app_id": receiver, "name": receiver},
        "user": {"uuid": user.uuid, "id": user.id, "kind": user.kind},
        "scopes": scopes,
    })
}

fn router(
    pool: &PgPool,
    accounts: &Accounts,
    issuers: &str,
    webhook: bool,
) -> anyhow::Result<Router> {
    test_router(pool, accounts, issuers, webhook, false)
}

fn test_router(
    pool: &PgPool,
    accounts: &Accounts,
    issuers: &str,
    webhook: bool,
    collaboration: bool,
) -> anyhow::Result<Router> {
    router_with_recipients(pool, accounts, issuers, webhook, collaboration, &[])
}

fn router_with_recipients(
    pool: &PgPool,
    accounts: &Accounts,
    issuers: &str,
    webhook: bool,
    collaboration: bool,
    report_recipients: &[String],
) -> anyhow::Result<Router> {
    let settings = AccountsSettings {
        issuer: Some(ISSUER.to_owned()),
        pages_url: None,
        backend_url: accounts.server.uri().parse()?,
        app_id: "commit".to_owned(),
        app_secret: Some(SecretString::from(APP_SECRET)),
        webhook_secret: webhook.then(|| SecretString::from(WEBHOOK_SECRET)),
        proof_issuers: ProofIssuers::parse(issuers, silicon_commit::application::scopes::ALL)
            .map_err(anyhow::Error::msg)?,
    };
    let identity: Arc<dyn IdentityProvider> = Arc::new(AccountsIdentity::new(
        &settings,
        pool.clone(),
        Duration::from_secs(2),
        Duration::from_secs(5),
    )?);
    let limits = DomainLimits::default();
    let state = AppState::new(
        pool.clone(),
        Arc::clone(&identity),
        Arc::new(TodoService::new(
            pool.clone(),
            Arc::clone(&identity),
            limits,
            IDEMPOTENCY_TTL,
            AUDIT_RETENTION,
            TOMBSTONE_RETENTION,
        )),
        Arc::new(ProjectService::new(
            pool.clone(),
            Arc::clone(&identity),
            limits,
            IDEMPOTENCY_TTL,
            AUDIT_RETENTION,
        )),
        Arc::new(NotificationSettingsService::new(
            pool.clone(),
            Arc::clone(&identity),
            AUDIT_RETENTION,
        )),
        Arc::new(AccountService::new(
            pool.clone(),
            Arc::clone(&identity),
            TOMBSTONE_RETENTION,
            AUDIT_RETENTION,
        )),
        "http://127.0.0.1:4141/api/v1".parse()?,
    )
    .with_webhook_secret(settings.webhook_secret.clone())
    .with_report_recipients(report_recipients)
    .with_accounts("commit", ISSUER, accounts.server.uri());
    let state = if collaboration {
        state.with_collaboration_origins(&accounts.server.uri(), &accounts.server.uri())?
    } else {
        state
    };
    let server = ServerSettings {
        bind_addr: "127.0.0.1:0".parse()?,
        public_base_url: "http://127.0.0.1:4141/api/v1".parse()?,
        cors_allowed_origins: vec![],
        // Longer than all the slow answers of a stand-in together.
        request_timeout: Duration::from_secs(30),
        max_body_bytes: 1_048_576,
        concurrency_limit: 16,
        shutdown_delay: Duration::ZERO,
        shutdown_timeout: Duration::from_secs(1),
    };
    Ok(api::router(state, &server)?)
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
}

impl Reply {
    fn code(&self) -> &str {
        self.body["error"]["code"].as_str().unwrap_or_default()
    }
}

/// One request; `credential` is the whole Authorization value.
async fn call(
    app: &Router,
    method: Method,
    uri: &str,
    credential: Option<&str>,
    body: Option<Value>,
    extra: &[(&str, &str)],
) -> anyhow::Result<Reply> {
    let mut builder = Request::builder()
        .method(method.clone())
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(credential) = credential {
        builder = builder.header("authorization", credential);
    }
    if matches!(method, Method::POST | Method::PATCH | Method::PUT)
        && !uri.contains("/notification")
    {
        builder = builder.header("idempotency-key", format!("key-{}", new_uuid()));
    }
    for (name, value) in extra {
        builder = builder.header(*name, *value);
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let response = app.clone().oneshot(builder.body(body)?).await?;
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 1_048_576).await?;
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .with_context(|| String::from_utf8_lossy(&bytes).into_owned())?
    };
    Ok(Reply {
        status: parts.status,
        headers: parts.headers,
        body,
    })
}

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

async fn webhook(
    app: &Router,
    body: &Value,
    timestamp: i64,
    secret: &str,
) -> anyhow::Result<Reply> {
    let raw = body.to_string();
    let signature = sign_webhook(secret, timestamp, raw.as_bytes());
    let request = Request::builder()
        .method(Method::POST)
        .uri("/webhook/")
        .header("content-type", "application/json")
        .header("x-accounts-timestamp", timestamp.to_string())
        .header("x-accounts-signature", signature)
        .body(Body::from(raw))?;
    let response = app.clone().oneshot(request).await?;
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 1_048_576).await?;
    Ok(Reply {
        status: parts.status,
        headers: parts.headers,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    })
}

fn event(kind: &str, data: Value) -> Value {
    json!({
        "event_id": format!("evt_{}", new_uuid()), "type": kind, "app_id": "commit",
        "occurred_at": OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339).unwrap_or_default(),
        "data": data,
    })
}

#[tokio::test]
async fn access_tokens_are_verified_locally_and_refused_precisely() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("ada");
    let accounts = Accounts::start(&[&ada]).await;
    let app = router(&pool, &accounts, "", true)?;
    let token = accounts.token(&ada);
    accounts.userinfo(&token, &ada).await;

    let me = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&token)),
        None,
        &[],
    )
    .await?;
    ensure!(me.status == StatusCode::OK, "{:?} {}", me.status, me.body);
    ensure!(me.body["uuid"] == ada.uuid.as_str() && me.body["id"] == ada.id.as_str());
    ensure!(me.body["kind"] == "carbon" && me.body["email"] == "ada@example.test");
    ensure!(
        me.headers
            .get("x-commit-api-version")
            .is_some_and(|value| value == "2")
    );

    let unsigned = call(&app, Method::GET, "/api/v1/me", None, None, &[]).await?;
    ensure!(unsigned.status == StatusCode::UNAUTHORIZED && unsigned.code() == "unauthenticated");
    let tampered = {
        let mut parts = token.split('.').map(str::to_owned).collect::<Vec<_>>();
        let mut forged = claims(&ada);
        forged["sub"] = json!(new_uuid());
        parts[1] = URL_SAFE_NO_PAD.encode(forged.to_string());
        parts.join(".")
    };
    let rotated = mint(&signing_key(9), "k2", &claims(&ada));
    for (credential, expected) in [
        (
            accounts.token_with(&ada, |c| c["aud"] = json!("remind")),
            "token_wrong_audience",
        ),
        (
            accounts.token_with(&ada, |c| c["iss"] = json!("https://accounts.example")),
            "token_wrong_issuer",
        ),
        (
            accounts.token_with(&ada, |c| c["exp"] = json!(now() - 3_600)),
            "token_expired",
        ),
        (rotated, "token_unknown_key"),
        (tampered, "token_bad_signature"),
        ("not-a-jwt".to_owned(), "token_malformed"),
    ] {
        let reply = call(
            &app,
            Method::GET,
            "/api/v1/me",
            Some(&bearer(&credential)),
            None,
            &[],
        )
        .await?;
        ensure!(
            reply.status == StatusCode::UNAUTHORIZED && reply.code() == expected,
            "expected {expected}, got {:?} {}",
            reply.status,
            reply.body
        );
        ensure!(reply.headers.get("www-authenticate").is_some());
    }

    // IAM-era headers and contract 1 are refused with a precise answer.
    let retired = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&token)),
        None,
        &[("x-org-id", "tos")],
    )
    .await?;
    ensure!(retired.status == StatusCode::BAD_REQUEST && retired.code() == "retired_header");
    let old_contract = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&token)),
        None,
        &[("x-commit-api-version", "1")],
    )
    .await?;
    ensure!(
        old_contract.status == StatusCode::NOT_ACCEPTABLE
            && old_contract.code() == "unsupported_contract"
    );
    let basic = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some("Basic YTpi"),
        None,
        &[],
    )
    .await?;
    ensure!(basic.code() == "unsupported_authorization_scheme");

    // Public sign-in metadata needs no credential.
    let metadata = call(&app, Method::GET, "/api/v1/accounts", None, None, &[]).await?;
    ensure!(metadata.status == StatusCode::OK);
    ensure!(metadata.body["app_id"] == "commit" && metadata.body["accounts_url"] == ISSUER);
    Ok(())
}

/// Replaces one dot-separated part of a compact JWT.
fn with_part(token: &str, index: usize, value: &[u8]) -> String {
    let mut parts = token.split('.').map(str::to_owned).collect::<Vec<_>>();
    parts[index] = URL_SAFE_NO_PAD.encode(value);
    parts.join(".")
}

/// The same signature with the group order added to `S`: a second encoding that a lax
/// Ed25519 verifier would accept.
fn malleable(signature: &[u8]) -> Vec<u8> {
    const ORDER: [u8; 32] = [
        0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde,
        0x14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
    ];
    let mut out = signature.to_vec();
    let mut carry = 0_u16;
    for (byte, order) in out[32..].iter_mut().zip(ORDER) {
        let sum = u16::from(*byte) + u16::from(order) + carry;
        *byte = sum.to_le_bytes()[0];
        carry = sum >> 8;
    }
    out
}

#[tokio::test]
async fn tampered_and_expired_access_tokens_never_sign_in() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("ada");
    let accounts = Accounts::start(&[&ada]).await;
    let app = router(&pool, &accounts, "", true)?;
    let token = accounts.token(&ada);
    let signature = URL_SAFE_NO_PAD.decode(token.rsplit('.').next().unwrap_or_default())?;
    let mut flipped = signature.clone();
    flipped[0] ^= 1;

    // Clock tolerance applies to the start, never to expiry.
    let just_expired = accounts.token_with(&ada, |c| c["exp"] = json!(now() - 5));
    let early = accounts.token_with(&ada, |c| c["nbf"] = json!(now() + 5));
    for accepted in [&token, &early] {
        accounts.userinfo(accepted, &ada).await;
        let reply = call(
            &app,
            Method::GET,
            "/api/v1/me",
            Some(&bearer(accepted)),
            None,
            &[],
        )
        .await?;
        ensure!(
            reply.status == StatusCode::OK,
            "{:?} {}",
            reply.status,
            reply.body
        );
    }

    let mut wrong = Vec::new();
    for (case, credential, expected) in [
        ("expired five seconds ago", just_expired, "token_expired"),
        (
            "expired beyond the allowed skew",
            accounts.token_with(&ada, |c| c["exp"] = json!(now() - 60)),
            "token_expired",
        ),
        (
            "not valid yet",
            accounts.token_with(&ada, |c| c["nbf"] = json!(now() + 120)),
            "token_not_yet_valid",
        ),
        (
            "no expiry",
            accounts.token_with(&ada, |c| {
                c.as_object_mut().map(|claims| claims.remove("exp"));
            }),
            "token_malformed",
        ),
        (
            "an ID token, which has no sign-in id or membership id",
            accounts.token_with(&ada, |c| {
                if let Some(claims) = c.as_object_mut() {
                    claims.retain(|name, _| name != "fid" && name != "mid");
                }
            }),
            "token_missing_claim",
        ),
        (
            "a changed signature",
            with_part(&token, 2, &flipped),
            "token_bad_signature",
        ),
        (
            "a second encoding of the signature",
            with_part(&token, 2, &malleable(&signature)),
            "token_bad_signature",
        ),
        (
            "a shortened signature",
            with_part(&token, 2, &signature[..63]),
            "token_bad_signature",
        ),
        (
            "no signature",
            with_part(&token, 2, &[]),
            "token_bad_signature",
        ),
        (
            "another key under the published key id",
            mint(&signing_key(9), "k1", &claims(&ada)),
            "token_bad_signature",
        ),
        (
            "an expiry extended after signing",
            {
                let mut extended = claims(&ada);
                extended["exp"] = json!(now() + 86_400);
                with_part(&token, 1, extended.to_string().as_bytes())
            },
            "token_bad_signature",
        ),
        (
            "a symmetric algorithm",
            with_part(&token, 0, br#"{"alg":"HS256","typ":"JWT","kid":"k1"}"#),
            "token_unsupported_algorithm",
        ),
        (
            "no algorithm",
            with_part(&token, 0, br#"{"alg":"none","typ":"JWT","kid":"k1"}"#),
            "token_malformed",
        ),
    ] {
        let reply = call(
            &app,
            Method::GET,
            "/api/v1/me",
            Some(&bearer(&credential)),
            None,
            &[],
        )
        .await?;
        if reply.status != StatusCode::UNAUTHORIZED
            || reply.code() != expected
            || !reply.headers.contains_key("www-authenticate")
        {
            wrong.push(format!(
                "{case}: expected {expected}, got {} {}",
                reply.status,
                reply.code()
            ));
        }
    }
    ensure!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

#[tokio::test]
async fn accounts_webhooks_are_verified_deduplicated_and_end_sessions() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("hooked");
    let accounts = Accounts::start(&[&ada]).await;
    let app = router(&pool, &accounts, "", true)?;
    let early = accounts.token_with(&ada, |c| c["iat"] = json!(now() - 120));
    accounts.userinfo(&early, &ada).await;
    let first = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&early)),
        None,
        &[],
    )
    .await?;
    ensure!(first.status == StatusCode::OK, "{}", first.body);

    // Signature and timestamp are checked over the raw body.
    let renamed = event(
        "account.id_changed",
        json!({"uuid": ada.uuid, "membership_id": format!("commit:{}", ada.uuid), "kind": "carbon",
               "old_id": ada.id, "new_id": "c:hooked-renamed"}),
    );
    let forged = webhook(&app, &renamed, now(), "whsec_someone_else").await?;
    ensure!(
        forged.status == StatusCode::UNAUTHORIZED && forged.code() == "invalid_webhook_signature"
    );
    let stale = webhook(&app, &renamed, now() - 600, WEBHOOK_SECRET).await?;
    ensure!(stale.status == StatusCode::UNAUTHORIZED, "{}", stale.body);
    let garbage = webhook(&app, &json!({"hello": "world"}), now(), WEBHOOK_SECRET).await?;
    ensure!(garbage.status == StatusCode::BAD_REQUEST && garbage.code() == "invalid_webhook_body");

    let applied = webhook(&app, &renamed, now(), WEBHOOK_SECRET).await?;
    ensure!(
        applied.status == StatusCode::OK && applied.body["applied"] == true,
        "{}",
        applied.body
    );
    let replayed = webhook(&app, &renamed, now(), WEBHOOK_SECRET).await?;
    ensure!(replayed.status == StatusCode::OK && replayed.body["applied"] == false);
    let me = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&early)),
        None,
        &[],
    )
    .await?;
    ensure!(me.body["id"] == "c:hooked-renamed", "{}", me.body);

    // Unknown event types are recorded and acknowledged.
    let future = webhook(
        &app,
        &event("account.something_new", json!({"uuid": ada.uuid})),
        now(),
        WEBHOOK_SECRET,
    )
    .await?;
    ensure!(future.status == StatusCode::OK && future.body["applied"] == true);

    // Signing out everywhere refuses tokens issued before the event; later sign-ins work.
    let signed_out = webhook(
        &app,
        &event(
            "membership.signed_out",
            json!({"uuid": ada.uuid, "reason": "signed_out_everywhere"}),
        ),
        now(),
        WEBHOOK_SECRET,
    )
    .await?;
    ensure!(signed_out.status == StatusCode::OK, "{}", signed_out.body);
    let refused = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&early)),
        None,
        &[],
    )
    .await?;
    ensure!(
        refused.status == StatusCode::UNAUTHORIZED && refused.code() == "session_ended",
        "{}",
        refused.body
    );
    let later = accounts.token_with(&ada, |c| c["iat"] = json!(now() + 2));
    let fresh = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&later)),
        None,
        &[],
    )
    .await?;
    ensure!(fresh.status == StatusCode::OK, "{}", fresh.body);

    // A deleted account can never act again.
    let deleted = webhook(
        &app,
        &event("account.deleted", json!({"uuid": ada.uuid})),
        now(),
        WEBHOOK_SECRET,
    )
    .await?;
    ensure!(deleted.status == StatusCode::OK, "{}", deleted.body);
    let after = accounts.token_with(&ada, |c| c["iat"] = json!(now() + 60));
    let gone = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&after)),
        None,
        &[],
    )
    .await?;
    ensure!(
        gone.status == StatusCode::UNAUTHORIZED && gone.code() == "account_deleted",
        "{}",
        gone.body
    );

    // Without the secret configured, deliveries are refused rather than trusted.
    let unconfigured = router(&pool, &accounts, "", false)?;
    let refused = webhook(
        &unconfigured,
        &event("ping", json!({})),
        now(),
        WEBHOOK_SECRET,
    )
    .await?;
    ensure!(refused.status == StatusCode::SERVICE_UNAVAILABLE);
    Ok(())
}

#[tokio::test]
async fn proofs_act_for_an_account_only_with_scope_issuer_and_receiver() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("proven");
    let accounts = Accounts::start(&[&ada]).await;
    let app = router(
        &pool,
        &accounts,
        "commit.todos.list=interface,commit.todos.create=interface",
        true,
    )?;
    let scopes = ["commit.todos.list", "commit.todos.create"];
    // Verified once per process (two routers below), then reused for the proof's short cache window.
    accounts
        .proof(
            "sap_interface_ok",
            valid_proof("interface", "commit", &ada, &scopes),
            2,
        )
        .await;
    accounts
        .proof("sap_from_dm", valid_proof("dm", "commit", &ada, &scopes), 1)
        .await;
    accounts
        .proof(
            "sap_for_remind",
            valid_proof("interface", "remind", &ada, &scopes),
            1,
        )
        .await;
    accounts
        .proof(
            "sap_unknown",
            json!({"valid": false, "expires_at": null}),
            1,
        )
        .await;
    let mut app_proof = valid_proof("interface", "commit", &ada, &scopes);
    app_proof["kind"] = json!("app_verification");
    app_proof["user"] = Value::Null;
    accounts.proof("sap_app_only", app_proof, 1).await;

    let listed = call(
        &app,
        Method::GET,
        "/api/v1/todos",
        Some("Proof sap_interface_ok"),
        None,
        &[],
    )
    .await?;
    ensure!(
        listed.status == StatusCode::OK,
        "{:?} {}",
        listed.status,
        listed.body
    );
    let created = call(
        &app,
        Method::POST,
        "/api/v1/todos",
        Some("Proof sap_interface_ok"),
        Some(json!({"title": "Book the venue", "assigned_to": ada.id})),
        &[],
    )
    .await?;
    ensure!(
        created.status == StatusCode::CREATED,
        "{:?} {}",
        created.status,
        created.body
    );
    ensure!(created.body["assigned_by"]["uuid"] == ada.uuid.as_str());
    let todo_id: uuid::Uuid = created.body["id"].as_str().context("todo id")?.parse()?;
    // The acting app is recorded with the work it did for the account.
    let via: Option<String> = sqlx::query_scalar(
        "SELECT changes->>'via_app' FROM commit.todo_activity WHERE todo_id = $1 AND activity_type = 'created'",
    )
    .bind(todo_id)
    .fetch_one(&pool)
    .await?;
    ensure!(via.as_deref() == Some("interface"));
    // The transitional alias is retired; proofs use the standard routes.
    let alias = call(
        &app,
        Method::GET,
        "/api/v1/obo/todos/list",
        Some("Proof sap_interface_ok"),
        None,
        &[],
    )
    .await?;
    ensure!(alias.status == StatusCode::NOT_FOUND, "{}", alias.body);

    for (credential, uri, status, code) in [
        (
            "Proof sap_interface_ok",
            "/api/v1/projects",
            StatusCode::FORBIDDEN,
            "proof_scope_missing",
        ),
        (
            "Proof sap_from_dm",
            "/api/v1/todos",
            StatusCode::FORBIDDEN,
            "proof_issuer_not_allowed",
        ),
        (
            "Proof sap_for_remind",
            "/api/v1/todos",
            StatusCode::UNAUTHORIZED,
            "proof_wrong_receiver",
        ),
        (
            "Proof sap_unknown",
            "/api/v1/todos",
            StatusCode::UNAUTHORIZED,
            "proof_invalid",
        ),
        (
            "Proof sap_app_only",
            "/api/v1/todos",
            StatusCode::UNAUTHORIZED,
            "proof_without_account",
        ),
        (
            "Proof sapr_refresh",
            "/api/v1/todos",
            StatusCode::UNAUTHORIZED,
            "proof_malformed",
        ),
    ] {
        let reply = call(&app, Method::GET, uri, Some(credential), None, &[]).await?;
        ensure!(
            reply.status == status && reply.code() == code,
            "{credential} {uri}: expected {code}, got {:?} {}",
            reply.status,
            reply.body
        );
    }

    // With no COMMIT_PROOF_ISSUERS, no app may act for anyone.
    let closed = router(&pool, &accounts, "", true)?;
    let refused = call(
        &closed,
        Method::GET,
        "/api/v1/todos",
        Some("Proof sap_interface_ok"),
        None,
        &[],
    )
    .await?;
    ensure!(
        refused.status == StatusCode::FORBIDDEN && refused.code() == "proof_issuer_not_allowed"
    );
    Ok(())
}

#[tokio::test]
async fn every_route_family_applies_the_circle_and_the_custodian_rule() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("routes-ada");
    let scout = Account::silicon("routes-scout", &ada);
    let bea = Account::carbon("routes-bea");
    let helper = Account::silicon("routes-helper", &bea);
    let cy = Account::carbon("routes-cy");
    let accounts = Accounts::start(&[&ada, &scout, &bea, &helper, &cy]).await;
    let app = router(&pool, &accounts, "", true)?;
    let tokens = [&ada, &scout, &bea, &helper, &cy].map(|account| accounts.token(account));
    let [ada_token, scout_token, bea_token, helper_token, cy_token] = tokens.clone();
    for (token, account) in tokens.iter().zip([&ada, &scout, &bea, &helper, &cy]) {
        accounts.userinfo(token, account).await;
        accounts.introspection(token, true).await;
        // Commit learns each account (and so each custodian link) on first sight.
        let me = call(
            &app,
            Method::GET,
            "/api/v1/me",
            Some(&bearer(token)),
            None,
            &[],
        )
        .await?;
        ensure!(me.status == StatusCode::OK, "{}", me.body);
    }
    let me = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&ada_token)),
        None,
        &[],
    )
    .await?;
    ensure!(
        me.body["silicons"][0]["uuid"] == scout.uuid.as_str(),
        "{}",
        me.body
    );

    // Names that are no account (malformed, or unknown to Accounts) are precise 422s.
    for unknown in ["me", "c:nobody-at-all", "zz"] {
        let reply = call(
            &app,
            Method::POST,
            "/api/v1/todos",
            Some(&bearer(&ada_token)),
            Some(json!({"title": "Nobody", "assigned_to": unknown})),
            &[],
        )
        .await?;
        ensure!(
            reply.status == StatusCode::UNPROCESSABLE_ENTITY
                && reply.body["error"]["details"]["assigned_to"].is_string(),
            "{unknown}: {:?} {}",
            reply.status,
            reply.body
        );
    }

    // Todos: a Silicon outside the circle takes work only from accounts it allowed.
    let todo = json!({"title": "Translate the brief", "assigned_to": helper.id});
    let closed = call(
        &app,
        Method::POST,
        "/api/v1/todos",
        Some(&bearer(&scout_token)),
        Some(todo.clone()),
        &[],
    )
    .await?;
    ensure!(
        closed.status == StatusCode::FORBIDDEN && closed.code() == "silicon_not_reachable",
        "{}",
        closed.body
    );
    let allowlist = format!("/api/v1/silicons/{}/allowed-accounts", helper.id);
    let not_custodian = call(
        &app,
        Method::PUT,
        &format!("{allowlist}/{}", scout.id),
        Some(&bearer(&ada_token)),
        None,
        &[],
    )
    .await?;
    ensure!(
        not_custodian.status == StatusCode::FORBIDDEN && not_custodian.code() == "not_custodian"
    );
    let allowed = call(
        &app,
        Method::PUT,
        &format!("{allowlist}/{}", scout.id),
        Some(&bearer(&bea_token)),
        None,
        &[],
    )
    .await?;
    ensure!(allowed.status == StatusCode::OK, "{}", allowed.body);
    ensure!(allowed.body["allowed"][0]["account"]["uuid"] == scout.uuid.as_str());
    let listed = call(
        &app,
        Method::GET,
        &allowlist,
        Some(&bearer(&helper_token)),
        None,
        &[],
    )
    .await?;
    ensure!(
        listed.body["allowed"]
            .as_array()
            .is_some_and(|items| items.len() == 1)
    );
    let created = call(
        &app,
        Method::POST,
        "/api/v1/todos",
        Some(&bearer(&scout_token)),
        Some(todo),
        &[],
    )
    .await?;
    ensure!(created.status == StatusCode::CREATED, "{}", created.body);
    let todo_path = format!(
        "/api/v1/todos/{}",
        created.body["id"].as_str().context("id")?
    );
    for (token, expected) in [
        (&ada_token, StatusCode::OK),    // the owner's custodian
        (&bea_token, StatusCode::OK),    // the assignee's custodian
        (&helper_token, StatusCode::OK), // the assignee
        (&cy_token, StatusCode::NOT_FOUND),
    ] {
        let reply = call(
            &app,
            Method::GET,
            &todo_path,
            Some(&bearer(token)),
            None,
            &[],
        )
        .await?;
        ensure!(
            reply.status == expected,
            "{todo_path}: {:?} {}",
            reply.status,
            reply.body
        );
    }
    // The custodian changes its Silicon's work as itself.
    let renamed = call(
        &app,
        Method::PATCH,
        &todo_path,
        Some(&bearer(&ada_token)),
        Some(json!({"title": "Translate the whole brief"})),
        &[],
    )
    .await?;
    ensure!(renamed.status == StatusCode::OK, "{}", renamed.body);
    let outsider_patch = call(
        &app,
        Method::PATCH,
        &todo_path,
        Some(&bearer(&bea_token)),
        Some(json!({"title": "Not yours"})),
        &[],
    )
    .await?;
    ensure!(
        outsider_patch.status == StatusCode::FORBIDDEN,
        "{}",
        outsider_patch.body
    );

    // Projects: public means "the owner's circle"; private means members only.
    let project = call(
        &app,
        Method::POST,
        "/api/v1/projects",
        Some(&bearer(&scout_token)),
        Some(json!({"name": "Routes launch", "silicon_ids": [scout.id]})),
        &[],
    )
    .await?;
    ensure!(project.status == StatusCode::CREATED, "{}", project.body);
    let project_path = format!(
        "/api/v1/projects/{}",
        project.body["id"].as_str().context("id")?
    );
    let circle_read = call(
        &app,
        Method::GET,
        &project_path,
        Some(&bearer(&ada_token)),
        None,
        &[],
    )
    .await?;
    ensure!(circle_read.status == StatusCode::OK);
    let stranger_read = call(
        &app,
        Method::GET,
        &project_path,
        Some(&bearer(&cy_token)),
        None,
        &[],
    )
    .await?;
    ensure!(stranger_read.status == StatusCode::NOT_FOUND);
    // Changing visibility is checked online: a sign-in Accounts revoked cannot do it.
    let revoked = accounts.token_with(&scout, |c| c["jti"] = json!("revoked"));
    accounts.introspection(&revoked, false).await;
    let refused = call(
        &app,
        Method::PATCH,
        &project_path,
        Some(&bearer(&revoked)),
        Some(json!({"private": true})),
        &[],
    )
    .await?;
    ensure!(
        refused.status == StatusCode::UNAUTHORIZED && refused.code() == "token_revoked",
        "{}",
        refused.body
    );
    let private = call(
        &app,
        Method::PATCH,
        &project_path,
        Some(&bearer(&scout_token)),
        Some(json!({"private": true})),
        &[],
    )
    .await?;
    ensure!(private.status == StatusCode::OK, "{}", private.body);
    // ada still reads it as the custodian of a member Silicon.
    let custodian_read = call(
        &app,
        Method::GET,
        &project_path,
        Some(&bearer(&ada_token)),
        None,
        &[],
    )
    .await?;
    ensure!(custodian_read.status == StatusCode::OK);

    // Notification settings: the Silicon, or its custodian with ?silicon=.
    let settings_path = format!("/api/v1/notification-settings?silicon={}", scout.id);
    let custodian_settings = call(
        &app,
        Method::GET,
        &settings_path,
        Some(&bearer(&ada_token)),
        None,
        &[],
    )
    .await?;
    ensure!(
        custodian_settings.status == StatusCode::OK,
        "{}",
        custodian_settings.body
    );
    let stranger_settings = call(
        &app,
        Method::GET,
        &settings_path,
        Some(&bearer(&bea_token)),
        None,
        &[],
    )
    .await?;
    ensure!(
        stranger_settings.status == StatusCode::FORBIDDEN
            && stranger_settings.code() == "not_custodian"
    );
    let carbon_settings = call(
        &app,
        Method::GET,
        "/api/v1/notification-settings",
        Some(&bearer(&ada_token)),
        None,
        &[],
    )
    .await?;
    ensure!(
        carbon_settings.status == StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        carbon_settings.body
    );

    // Email: one preference per account, defaulting to the email shared with Commit.
    let email = call(
        &app,
        Method::GET,
        "/api/v1/email-settings",
        Some(&bearer(&ada_token)),
        None,
        &[],
    )
    .await?;
    ensure!(
        email.body["email"] == "routes-ada@example.test" && email.body["saved"] == false,
        "{}",
        email.body
    );
    let silicon_email = call(
        &app,
        Method::GET,
        "/api/v1/email-settings",
        Some(&bearer(&scout_token)),
        None,
        &[],
    )
    .await?;
    ensure!(
        silicon_email.body["email"] == "" && silicon_email.body["hint"].is_string(),
        "{}",
        silicon_email.body
    );
    Ok(())
}

#[tokio::test]
async fn me_names_a_custodian_that_never_used_commit() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("unstored-ada");
    let scout = Account::silicon("unstored-scout", &ada);
    let accounts = Accounts::start(&[&ada, &scout]).await;
    let app = router(&pool, &accounts, "", true)?;
    let token = accounts.token(&scout);
    accounts.userinfo(&token, &scout).await;
    // Only the Silicon has used Commit: its custodian is looked up (and the lookup cached).
    for _ in 0..2 {
        let me = call(
            &app,
            Method::GET,
            "/api/v1/me",
            Some(&bearer(&token)),
            None,
            &[],
        )
        .await?;
        ensure!(me.status == StatusCode::OK, "{}", me.body);
        ensure!(
            me.body["custodian"] == json!({"type": "carbon", "id": ada.id, "uuid": ada.uuid}),
            "{}",
            me.body
        );
    }
    let lookups = accounts
        .server
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.url.path() == format!("/v1/accounts/{}", ada.uuid))
        .count();
    ensure!(
        lookups == 1,
        "the custodian is looked up once, then cached ({lookups})"
    );
    // Nothing is stored for the custodian, so its own first sign-in reads userinfo.
    let stored: Option<String> =
        sqlx::query_scalar("SELECT public_id FROM commit.accounts WHERE uuid = $1")
            .bind(&ada.uuid)
            .fetch_optional(&pool)
            .await?;
    ensure!(stored.is_none(), "{stored:?}");
    Ok(())
}

#[tokio::test]
async fn an_account_named_before_it_used_commit_reads_its_own_view_at_sign_in() -> anyhow::Result<()>
{
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("named-ada");
    let bea = Account::carbon("named-bea");
    let accounts = Accounts::start(&[&ada, &bea]).await;
    let app = router(&pool, &accounts, "", true)?;
    let ada_token = accounts.token(&ada);
    accounts.userinfo(&ada_token, &ada).await;
    let bea_token = accounts.token(&bea);
    accounts.userinfo(&bea_token, &bea).await;

    // Ada names Bea before Bea ever used Commit: Commit stores Bea from a lookup, which
    // carries no shared email.
    let created = call(
        &app,
        Method::POST,
        "/api/v1/todos",
        Some(&bearer(&ada_token)),
        Some(json!({"title": "Read the brief", "assigned_to": bea.id})),
        &[],
    )
    .await?;
    ensure!(created.status == StatusCode::CREATED, "{}", created.body);

    // Bea's first sign-in still reads her own view: the email she shared with Commit.
    let me = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&bea_token)),
        None,
        &[],
    )
    .await?;
    ensure!(me.status == StatusCode::OK, "{}", me.body);
    ensure!(me.body["email"] == json!(bea.email), "{}", me.body);
    let version: i64 =
        sqlx::query_scalar("SELECT accounts_version FROM commit.accounts WHERE uuid = $1")
            .bind(&bea.uuid)
            .fetch_one(&pool)
            .await?;
    ensure!(
        version == 1,
        "the row is marked as read from Bea's own view ({version})"
    );
    Ok(())
}

#[tokio::test]
async fn a_token_from_the_cutoffs_own_second_is_decided_by_silicon_accounts() -> anyhow::Result<()>
{
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("second-ada");
    let accounts = Accounts::start(&[&ada]).await;
    let app = router(&pool, &accounts, "", true)?;
    let first = accounts.token(&ada);
    accounts.userinfo(&first, &ada).await;
    let me = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&first)),
        None,
        &[],
    )
    .await?;
    ensure!(me.status == StatusCode::OK, "{}", me.body);

    // Ada removed Commit's access half a second into second T.
    let second = now() - 3;
    let base = OffsetDateTime::from_unix_timestamp(second)?;
    let occurred = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.500Z",
        base.year(),
        u8::from(base.month()),
        base.day(),
        base.hour(),
        base.minute(),
        base.second()
    );
    let removal = json!({
        "event_id": format!("evt_{}", new_uuid()), "type": "membership.access_removed",
        "app_id": "commit", "occurred_at": occurred,
        "data": {"uuid": ada.uuid, "membership_id": format!("commit:{}", ada.uuid)},
    });
    let delivered = webhook(&app, &removal, now(), WEBHOOK_SECRET).await?;
    ensure!(delivered.status == StatusCode::OK, "{}", delivered.body);

    // `iat` cannot tell which side of T.5 a token from second T is on; Silicon Accounts can.
    let earlier = accounts.token_with(&ada, |c| c["iat"] = json!(second));
    accounts.introspection(&earlier, false).await;
    let refused = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&earlier)),
        None,
        &[],
    )
    .await?;
    ensure!(
        refused.status == StatusCode::UNAUTHORIZED && refused.code() == "token_revoked",
        "a token from before the removal, in the same second: {} {}",
        refused.status,
        refused.body
    );
    let again = accounts.token_with(&ada, |c| {
        c["iat"] = json!(second);
        c["fid"] = json!("fam-signed-in-again");
    });
    accounts.introspection(&again, true).await;
    accounts.userinfo(&again, &ada).await;
    let accepted = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&again)),
        None,
        &[],
    )
    .await?;
    ensure!(
        accepted.status == StatusCode::OK,
        "a sign-in right after the removal, in the same second: {} {}",
        accepted.status,
        accepted.body
    );
    // The seconds around it need no question.
    let before = accounts.token_with(&ada, |c| c["iat"] = json!(second - 1));
    let refused = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&before)),
        None,
        &[],
    )
    .await?;
    ensure!(refused.code() == "session_ended", "{}", refused.body);
    let after = accounts.token_with(&ada, |c| c["iat"] = json!(second + 1));
    let accepted = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&after)),
        None,
        &[],
    )
    .await?;
    ensure!(accepted.status == StatusCode::OK, "{}", accepted.body);
    let introspections = accounts
        .server
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.url.path() == "/v1/oauth/introspect")
        .count();
    ensure!(
        introspections >= 4,
        "all four access tokens are introspected ({introspections})"
    );
    Ok(())
}

#[tokio::test]
async fn changes_that_widen_access_never_rest_on_a_cached_answer() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("widen-ada");
    let accounts = Accounts::start(&[&ada]).await;
    let app = router(&pool, &accounts, "commit.projects.update=interface", true)?;
    let token = accounts.token(&ada);
    accounts.userinfo(&token, &ada).await;
    accounts.introspection(&token, true).await;
    let created = call(
        &app,
        Method::POST,
        "/api/v1/projects",
        Some(&bearer(&token)),
        Some(json!({"name": "Widening"})),
        &[],
    )
    .await?;
    ensure!(created.status == StatusCode::CREATED, "{}", created.body);
    let project = format!(
        "/api/v1/projects/{}",
        created.body["id"].as_str().unwrap_or_default()
    );

    // Silicon Accounts says the token is live once; then Ada signs out (no webhook cutoff for
    // a sign-out Commit itself made), and it says the token is revoked.
    Mock::given(method("POST"))
        .and(path("/v1/oauth/introspect"))
        .and(body_string_contains(token.as_str()))
        .respond_with(|req: &wiremock::Request| {
            ResponseTemplate::new(200).set_body_json(introspection_answer(req))
        })
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&accounts.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/oauth/introspect"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"active": false})))
        .with_priority(2)
        .mount(&accounts.server)
        .await;
    let first = call(
        &app,
        Method::PATCH,
        &project,
        Some(&bearer(&token)),
        Some(json!({"private": true})),
        &[],
    )
    .await?;
    ensure!(first.status == StatusCode::OK, "{}", first.body);
    let second = call(
        &app,
        Method::PATCH,
        &project,
        Some(&bearer(&token)),
        Some(json!({"private": false})),
        &[],
    )
    .await?;
    ensure!(
        second.status == StatusCode::UNAUTHORIZED && second.code() == "token_revoked",
        "the second change asked again: {} {}",
        second.status,
        second.body
    );

    // The same for a proof: valid once, then revoked.
    let proof = "sap_widen_proof";
    Mock::given(method("POST"))
        .and(path("/v1/proofs/verify"))
        .and(body_string_contains(proof))
        .respond_with(ResponseTemplate::new(200).set_body_json(valid_proof(
            "interface",
            "commit",
            &ada,
            &["commit.projects.update"],
        )))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&accounts.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/proofs/verify"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"valid": false, "expires_at": null})),
        )
        .with_priority(2)
        .mount(&accounts.server)
        .await;
    let credential = format!("Proof {proof}");
    let first = call(
        &app,
        Method::PATCH,
        &project,
        Some(&credential),
        Some(json!({"private": true})),
        &[],
    )
    .await?;
    ensure!(first.status == StatusCode::OK, "{}", first.body);
    let second = call(
        &app,
        Method::PATCH,
        &project,
        Some(&credential),
        Some(json!({"private": false})),
        &[],
    )
    .await?;
    ensure!(
        second.status == StatusCode::UNAUTHORIZED && second.code() == "proof_invalid",
        "the second change verified again: {} {}",
        second.status,
        second.body
    );
    Ok(())
}

#[tokio::test]
async fn reads_at_the_same_moment_share_one_check_and_changes_never_do() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("ada");
    let accounts = Accounts::start(&[&ada]).await;
    let token = accounts.token(&ada);
    let credential = bearer(&token);
    // Slow enough that requests made together are all waiting for the same answer. Before each
    // question every read also asks the database, and on a busy computer one of them may get its
    // answer from there much later than the others. So the answers that count take long.
    let long = 3_000;
    let short = 500;
    let takes = Arc::new(AtomicU64::new(long));
    Mock::given(method("GET"))
        .and(path("/v1/userinfo"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(long))
                .set_body_json(ada.app_view()),
        )
        .with_priority(1)
        .mount(&accounts.server)
        .await;
    let active = Arc::new(AtomicBool::new(true));
    let says = Arc::clone(&active);
    let delay = Arc::clone(&takes);
    Mock::given(method("POST"))
        .and(path("/v1/oauth/introspect"))
        .respond_with(move |req: &wiremock::Request| {
            let mut answer = introspection_answer(req);
            answer["active"] = json!(says.load(Ordering::SeqCst));
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(delay.load(Ordering::SeqCst)))
                .set_body_json(answer)
        })
        .with_priority(1)
        .mount(&accounts.server)
        .await;
    let delay = Arc::clone(&takes);
    let context = json!({
        "account_uuid": ada.uuid, "organizations": [], "groups": [], "share_targets": []
    });
    Mock::given(method("GET"))
        .and(path("/v1/integrations/commit/me"))
        .respond_with(move |_: &wiremock::Request| {
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(delay.load(Ordering::SeqCst)))
                .set_body_json(&context)
        })
        .with_priority(1)
        .mount(&accounts.server)
        .await;
    let app = test_router(&pool, &accounts, "", false, true)?;
    let read = || {
        let (app, credential) = (app.clone(), credential.clone());
        tokio::spawn(async move {
            call(
                &app,
                Method::GET,
                "/api/v1/todos",
                Some(&credential),
                None,
                &[],
            )
            .await
        })
    };
    let asked = async || {
        let mut asked = (0, 0, 0);
        for request in accounts
            .server
            .received_requests()
            .await
            .unwrap_or_default()
        {
            match request.url.path() {
                "/v1/oauth/introspect" => asked.0 += 1,
                "/v1/integrations/commit/me" => asked.1 += 1,
                "/v1/userinfo" => asked.2 += 1,
                _ => {}
            }
        }
        asked
    };

    // Ten at once: one question to Accounts, one to Organizations, one for the account's details.
    let together: Vec<_> = (0..10).map(|_| read()).collect();
    for reply in together {
        let reply = reply.await??;
        ensure!(reply.status == StatusCode::OK, "{}", reply.body);
    }
    ensure!(asked().await == (1, 1, 1), "{:?}", asked().await);
    takes.store(short, Ordering::SeqCst);

    // Only the token is remembered. Team rights must still be current.
    ensure!(read().await??.status == StatusCode::OK);
    ensure!(asked().await == (1, 2, 1), "{:?}", asked().await);

    // A change asks for itself, also while a read is waiting.
    let waiting = read();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let change = call(
        &app,
        Method::POST,
        "/api/v1/todos",
        Some(&credential),
        Some(json!({"title": "A change", "assigned_to": ada.id})),
        &[],
    )
    .await?;
    ensure!(change.status == StatusCode::CREATED, "{}", change.body);
    ensure!(waiting.await??.status == StatusCode::OK);
    ensure!(asked().await == (2, 4, 1), "{:?}", asked().await);

    // Somebody who leaves does not take the answer from the others.
    let leaves = read();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let stays = read();
    tokio::time::sleep(Duration::from_millis(100)).await;
    leaves.abort();
    ensure!(leaves.await.is_err(), "the first read was still waiting");
    ensure!(stays.await??.status == StatusCode::OK);
    ensure!(asked().await == (2, 5, 1), "{:?}", asked().await);

    // No events from the stand-in. Even a missed sign-out expires in three minutes.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(180)).await;
    tokio::time::resume();
    active.store(false, Ordering::SeqCst);
    let refused = read().await??;
    ensure!(
        refused.status == StatusCode::UNAUTHORIZED && refused.code() == "token_revoked",
        "{}",
        refused.body
    );
    // What Accounts reports by webhook counts for reads that share a check that said yes. It has to
    // be saved before that check ends.
    active.store(true, Ordering::SeqCst);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(11)).await;
    tokio::time::resume();
    takes.store(long, Ordering::SeqCst);
    let first = read();
    tokio::time::sleep(Duration::from_millis(100)).await;
    sqlx::query("INSERT INTO commit.account_lifecycle(uuid,revoked_before) VALUES($1,now()) ON CONFLICT(uuid) DO UPDATE SET revoked_before=now()")
        .bind(&ada.uuid)
        .execute(&pool)
        .await?;
    for reply in [first, read()] {
        let reply = reply.await??;
        ensure!(
            reply.status == StatusCode::UNAUTHORIZED && reply.code() == "session_ended",
            "{}",
            reply.body
        );
    }
    Ok(())
}

#[tokio::test]
async fn bug_reports_go_to_the_people_in_the_settings_or_are_only_saved() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("report-ada");
    let accounts = Accounts::start(&[&ada]).await;
    let token = accounts.token(&ada);
    accounts.userinfo(&token, &ada).await;
    let credential = bearer(&token);
    let people = ["one@example.test".to_owned(), "two@example.test".to_owned()];
    for (recipients, saved_for, queued, status) in [
        (
            &people[..],
            "one@example.test,two@example.test",
            true,
            "pending",
        ),
        (&[], "", false, "failed"),
    ] {
        let app = router_with_recipients(&pool, &accounts, "", false, false, recipients)?;
        let reply = call(
            &app,
            Method::POST,
            "/api/v1/reports",
            Some(&credential),
            Some(json!({"message": "Steps to reproduce"})),
            &[],
        )
        .await?;
        ensure!(
            reply.status == StatusCode::OK && reply.body["queued"] == queued,
            "{} {}",
            reply.status,
            reply.body
        );
        let id: uuid::Uuid = reply.body["id"].as_str().context("an id")?.parse()?;
        let row: (String, String) =
            sqlx::query_as("SELECT recipient, status FROM commit.email_jobs WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await?;
        ensure!(row == (saved_for.to_owned(), status.to_owned()), "{row:?}");
        // Nothing stays waiting for other tests.
        sqlx::query("UPDATE commit.email_jobs SET status = 'delivered' WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_custodian_new_to_commit_can_use_it_right_after_a_transfer() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("xfer-ada");
    let scout = Account::silicon("xfer-scout", &ada);
    let bea = Account::carbon("xfer-bea");
    let accounts = Accounts::start(&[&ada, &scout, &bea]).await;
    let app = router(&pool, &accounts, "", true)?;
    let scout_token = accounts.token(&scout);
    accounts.userinfo(&scout_token, &scout).await;
    let me = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&scout_token)),
        None,
        &[],
    )
    .await?;
    ensure!(me.status == StatusCode::OK, "{}", me.body);

    // Ada hands the Silicon to Bea, who never used Commit: the event stores a row for Bea.
    let moved = webhook(
        &app,
        &event(
            "silicon.custodian_changed",
            json!({"uuid": scout.uuid, "membership_id": format!("commit:{}", scout.uuid),
                   "from": {"uuid": ada.uuid, "id": ada.id}, "to": {"uuid": bea.uuid, "id": bea.id}}),
        ),
        now(),
        WEBHOOK_SECRET,
    )
    .await?;
    ensure!(
        moved.status == StatusCode::OK && moved.body["applied"] == true,
        "{}",
        moved.body
    );

    // A profile event from before the transfer may have a higher profile version.
    // Its embedded identity fields must not restore the former custodian.
    let mut late = event(
        "account.updated",
        json!({"uuid": scout.uuid,
        "account": {"uuid": scout.uuid, "membership_id":format!("commit:{}",scout.uuid),
        "kind":"silicon", "id":scout.id, "display_name":"Scout revised", "pfp_url":"",
        "version":99, "custodian":{"uuid":ada.uuid,"id":ada.id}}}),
    );
    late["occurred_at"] = json!(
        (OffsetDateTime::now_utc() - time::Duration::minutes(1))
            .format(&time::format_description::well_known::Rfc3339)?
    );
    ensure!(webhook(&app, &late, now(), WEBHOOK_SECRET).await?.status == StatusCode::OK);

    // Bea's first requests read that row: they must work, and keep working.
    let bea_token = accounts.token(&bea);
    accounts.userinfo(&bea_token, &bea).await;
    for attempt in 1..=2 {
        let me = call(
            &app,
            Method::GET,
            "/api/v1/me",
            Some(&bearer(&bea_token)),
            None,
            &[],
        )
        .await?;
        ensure!(
            me.status == StatusCode::OK,
            "Bea's request {attempt}: {} {}",
            me.status,
            me.body
        );
        ensure!(
            me.body["silicons"] == json!([{"type": "silicon", "id": scout.id, "uuid": scout.uuid}]),
            "{}",
            me.body
        );
    }
    let me = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&scout_token)),
        None,
        &[],
    )
    .await?;
    ensure!(
        me.status == StatusCode::OK && me.body["custodian"]["uuid"] == json!(bea.uuid),
        "{} {}",
        me.status,
        me.body
    );
    Ok(())
}

#[tokio::test]
async fn an_account_first_seen_while_silicon_accounts_fails_recovers() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("outage-ada");
    // Silicon Accounts cannot answer anything about Ada for two attempts, then recovers.
    let accounts = Accounts::start(&[]).await;
    let app = router(&pool, &accounts, "", true)?;
    let token = accounts.token(&ada);
    for (route, priority) in [
        ("/v1/userinfo".to_owned(), 1),
        (format!("/v1/accounts/{}", ada.uuid), 1),
    ] {
        Mock::given(method("GET"))
            .and(path(route))
            // 500 rather than 503: the client retries 502 to 504 once by itself.
            .respond_with(ResponseTemplate::new(500).set_body_json(json!({
                "error": {"code": "server_error", "message": "try again"}
            })))
            .up_to_n_times(2)
            .with_priority(priority)
            .mount(&accounts.server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/v1/userinfo"))
        .and(header("authorization", format!("Bearer {token}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(ada.app_view()))
        .with_priority(2)
        .mount(&accounts.server)
        .await;
    for attempt in 1..=3 {
        let me = call(
            &app,
            Method::GET,
            "/api/v1/me",
            Some(&bearer(&token)),
            None,
            &[],
        )
        .await?;
        ensure!(
            me.status == StatusCode::OK,
            "request {attempt}: {} {}",
            me.status,
            me.body
        );
    }
    // Once Silicon Accounts answers, the row is refreshed from Ada's own view.
    let (email, finite): (Option<String>, bool) = sqlx::query_as(
        "SELECT email, refreshed_at > now() - interval '1 minute' FROM commit.accounts WHERE uuid = $1",
    )
    .bind(&ada.uuid)
    .fetch_one(&pool)
    .await?;
    ensure!(email == ada.email && finite, "{email:?} {finite}");
    Ok(())
}

#[tokio::test]
async fn todo_edits_cannot_restore_or_widen_private_project_membership() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("todo-share-ada");
    let bea = Account::carbon("todo-share-bea");
    let cy = Account::carbon("todo-share-cy");
    let accounts = Accounts::start(&[&ada, &bea, &cy]).await;
    let app = router(&pool, &accounts, "", true)?;
    let ada_token = accounts.token(&ada);
    let bea_token = accounts.token(&bea);
    for (account, token) in [(&ada, &ada_token), (&bea, &bea_token)] {
        accounts.userinfo(token, account).await;
        accounts.introspection(token, true).await;
        ensure!(
            call(
                &app,
                Method::GET,
                "/api/v1/me",
                Some(&bearer(token)),
                None,
                &[]
            )
            .await?
            .status
                == StatusCode::OK
        );
    }
    let project = call(
        &app,
        Method::POST,
        "/api/v1/projects",
        Some(&bearer(&ada_token)),
        Some(json!({"name":"Private planning", "private":true,"carbon_ids":[ada.id,bea.id]})),
        &[],
    )
    .await?;
    ensure!(
        project.status == StatusCode::CREATED,
        "project: {}",
        project.body
    );
    let project_id = project.body["id"].as_str().context("project id")?;
    let todo = call(
        &app,
        Method::POST,
        "/api/v1/todos",
        Some(&bearer(&bea_token)),
        Some(json!({"title":"Bea's work", "assigned_to":bea.id,"project_id":project_id})),
        &[],
    )
    .await?;
    ensure!(todo.status == StatusCode::CREATED, "todo: {}", todo.body);
    let todo_path = format!(
        "/api/v1/todos/{}",
        todo.body["id"].as_str().context("todo id")?
    );
    let removed = call(
        &app,
        Method::PATCH,
        &format!("/api/v1/projects/{project_id}"),
        Some(&bearer(&ada_token)),
        Some(json!({"carbon_ids":[ada.id]})),
        &[],
    )
    .await?;
    ensure!(
        removed.status == StatusCode::OK,
        "removed: {}",
        removed.body
    );
    let changed = call(
        &app,
        Method::PATCH,
        &todo_path,
        Some(&bearer(&bea_token)),
        Some(json!({"title":"Still Bea's work"})),
        &[],
    )
    .await?;
    ensure!(
        changed.status == StatusCode::OK,
        "changed: {}",
        changed.body
    );
    ensure!(
        call(
            &app,
            Method::GET,
            &format!("/api/v1/projects/{project_id}"),
            Some(&bearer(&bea_token)),
            None,
            &[]
        )
        .await?
        .status
            == StatusCode::NOT_FOUND
    );
    let widened = call(
        &app,
        Method::PATCH,
        &todo_path,
        Some(&bearer(&bea_token)),
        Some(json!({"assigned_to":cy.id})),
        &[],
    )
    .await?;
    ensure!(
        widened.status == StatusCode::NOT_FOUND || widened.status == StatusCode::FORBIDDEN,
        "{}",
        widened.body
    );
    let unchanged = call(
        &app,
        Method::GET,
        &todo_path,
        Some(&bearer(&bea_token)),
        None,
        &[],
    )
    .await?;
    ensure!(
        unchanged.body["assigned_to"]["uuid"] == json!(bea.uuid),
        "{}",
        unchanged.body
    );
    Ok(())
}

#[tokio::test]
async fn lifecycle_before_first_use_survives_and_proofs_cannot_restore_access() -> anyhow::Result<()>
{
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    for (kind, code) in [
        ("membership.signed_out", "session_ended"),
        ("membership.access_removed", "session_ended"),
        ("account.deleted", "account_deleted"),
    ] {
        let account = Account::carbon("unseen");
        let accounts = Accounts::start(&[&account]).await;
        let app = router(&pool, &accounts, "commit.me.read=interface", true)?;
        let token = accounts.token(&account);
        accounts.userinfo(&token, &account).await;
        let delivered = webhook(
            &app,
            &event(kind, json!({"uuid":account.uuid})),
            now(),
            WEBHOOK_SECRET,
        )
        .await?;
        ensure!(delivered.status == StatusCode::OK, "{}", delivered.body);
        // Reconstruct the adapter as after a restart: this state must be durable.
        let app = router(&pool, &accounts, "commit.me.read=interface", true)?;
        let refused = call(
            &app,
            Method::GET,
            "/api/v1/me",
            Some(&bearer(&token)),
            None,
            &[],
        )
        .await?;
        ensure!(
            refused.status == StatusCode::UNAUTHORIZED && refused.code() == code,
            "{kind}: {}",
            refused.body
        );
        if kind == "membership.access_removed" {
            accounts
                .proof(
                    "sap_after_removal",
                    valid_proof("interface", "commit", &account, &["commit.me.read"]),
                    1,
                )
                .await;
            let refused = call(
                &app,
                Method::GET,
                "/api/v1/me",
                Some("Proof sap_after_removal"),
                None,
                &[],
            )
            .await?;
            ensure!(refused.code() == "app_access_removed", "{}", refused.body);
            let fresh = accounts.token_with(&account, |claims| claims["iat"] = json!(now()));
            accounts.userinfo(&fresh, &account).await;
            accounts.introspection(&fresh, true).await;
            let accepted = call(
                &app,
                Method::GET,
                "/api/v1/me",
                Some(&bearer(&fresh)),
                None,
                &[],
            )
            .await?;
            ensure!(accepted.status == StatusCode::OK, "{}", accepted.body);
            let accepted = call(
                &app,
                Method::GET,
                "/api/v1/me",
                Some("Proof sap_after_removal"),
                None,
                &[],
            )
            .await?;
            ensure!(accepted.status == StatusCode::OK, "{}", accepted.body);
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_definite_userinfo_refusal_never_falls_back_to_directory_identity() -> anyhow::Result<()>
{
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let account = Account::carbon("refused-view");
    let accounts = Accounts::start(&[&account]).await;
    let app = router(&pool, &accounts, "", true)?;
    Mock::given(method("GET"))
        .and(path("/v1/userinfo"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(json!({"error":{"code":"invalid_token","message":"Sign-in ended"}})),
        )
        .mount(&accounts.server)
        .await;
    let refused = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&accounts.token(&account))),
        None,
        &[],
    )
    .await?;
    ensure!(
        refused.status == StatusCode::UNAUTHORIZED && refused.code() == "session_ended",
        "{}",
        refused.body
    );
    Ok(())
}

#[tokio::test]
async fn stale_custody_is_refreshed_and_sql_never_grants_expired_relationships()
-> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let old = Account::carbon("stale-old");
    let new = Account::carbon("stale-new");
    let mut silicon = Account::silicon("stale-silicon", &old);
    let accounts = Accounts::start(&[&old, &new, &silicon]).await;
    let app = router(&pool, &accounts, "", true)?;
    for account in [&old, &new, &silicon] {
        let token = accounts.token(account);
        accounts.userinfo(&token, account).await;
        ensure!(
            call(
                &app,
                Method::GET,
                "/api/v1/me",
                Some(&bearer(&token)),
                None,
                &[]
            )
            .await?
            .status
                == StatusCode::OK
        );
    }
    sqlx::query("UPDATE commit.accounts SET refreshed_at=clock_timestamp()-interval '11 minutes' WHERE uuid=$1").bind(&silicon.uuid).execute(&pool).await?;
    let stale: bool = sqlx::query_scalar("SELECT commit.in_circle($1,$2)")
        .bind(&old.uuid)
        .bind(&silicon.uuid)
        .fetch_one(&pool)
        .await?;
    ensure!(!stale, "cached SQL custody must expire before refresh");
    silicon.custodian = Some((new.uuid.clone(), new.id.clone()));
    Mock::given(method("GET"))
        .and(path(format!("/v1/accounts/{}", silicon.uuid)))
        .respond_with(ResponseTemplate::new(200).set_body_json(silicon.summary()))
        .with_priority(1)
        .mount(&accounts.server)
        .await;
    let old_view = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&accounts.token(&old))),
        None,
        &[],
    )
    .await?;
    ensure!(
        old_view.status == StatusCode::OK && old_view.body["silicons"] == json!([]),
        "{}",
        old_view.body
    );
    let new_view = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&accounts.token(&new))),
        None,
        &[],
    )
    .await?;
    ensure!(
        new_view.body["silicons"][0]["uuid"] == silicon.uuid,
        "{}",
        new_view.body
    );
    let deleted = webhook(
        &app,
        &event("account.deleted", json!({"uuid":silicon.uuid})),
        now(),
        WEBHOOK_SECRET,
    )
    .await?;
    ensure!(deleted.status == StatusCode::OK, "{}", deleted.body);
    let custodian: Option<String> =
        sqlx::query_scalar("SELECT custodian_uuid FROM commit.accounts WHERE uuid=$1")
            .bind(&silicon.uuid)
            .fetch_one(&pool)
            .await?;
    ensure!(custodian.is_none());
    Ok(())
}

#[tokio::test]
async fn retired_uuid_tokens_cannot_recreate_the_old_account() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("retired-ada");
    let accounts = Accounts::start(&[&ada]).await;
    let app = router(&pool, &accounts, "", true)?;
    sqlx::query("INSERT INTO commit.accounts_uuid128_map(old_uuid,new_uuid,kind,mapping_sha256) VALUES($1,$2,'carbon','test')")
        .bind(&ada.uuid).bind(uuid::Uuid::new_v4().to_string()).execute(&pool).await?;
    let result = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&accounts.token(&ada))),
        None,
        &[],
    )
    .await?;
    ensure!(result.status == StatusCode::UNAUTHORIZED, "{}", result.body);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM commit.accounts WHERE uuid=$1")
        .bind(&ada.uuid)
        .fetch_one(&pool)
        .await?;
    ensure!(count == 0);
    Ok(())
}

#[tokio::test]
async fn retired_webhook_subjects_and_nested_custodians_cannot_return() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let owner = Account::carbon("uuid-fence-owner");
    let silicon = Account::silicon("uuid-fence-silicon", &owner);
    let old = format!("Old{}", &new_uuid()[..10]);
    let accounts = Accounts::start(&[&owner, &silicon]).await;
    let app = router(&pool, &accounts, "", true)?;
    let token = accounts.token(&silicon);
    accounts.userinfo(&token, &silicon).await;
    ensure!(
        call(
            &app,
            Method::GET,
            "/api/v1/me",
            Some(&bearer(&token)),
            None,
            &[]
        )
        .await?
        .status
            == StatusCode::OK
    );
    sqlx::query("INSERT INTO commit.accounts_uuid128_map(old_uuid,new_uuid,kind,mapping_sha256) VALUES($1,$2,'carbon','test')")
        .bind(&old).bind(uuid::Uuid::new_v4().to_string()).execute(&pool).await?;
    for (kind, data) in [
        ("membership.signed_out", json!({"uuid":old})),
        (
            "silicon.custodian_changed",
            json!({"uuid":silicon.uuid,"to":{"uuid":old,"id":"c:retired"}}),
        ),
        (
            "account.updated",
            json!({"uuid":silicon.uuid,"account":{"uuid":silicon.uuid,"kind":"silicon","id":silicon.id,"version":999,"custodian":{"uuid":old,"id":"c:retired"}}}),
        ),
    ] {
        let response = webhook(&app, &event(kind, data), now(), WEBHOOK_SECRET).await?;
        ensure!(response.status == StatusCode::OK, "{}", response.body);
    }
    let current: Option<String> =
        sqlx::query_scalar("SELECT custodian_uuid FROM commit.accounts WHERE uuid=$1")
            .bind(&silicon.uuid)
            .fetch_one(&pool)
            .await?;
    ensure!(current.as_deref() == Some(owner.uuid.as_str()));
    let recreated:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM commit.accounts WHERE uuid=$1) OR EXISTS(SELECT 1 FROM commit.account_lifecycle WHERE uuid=$1)").bind(&old).fetch_one(&pool).await?;
    ensure!(!recreated);
    Ok(())
}

async fn workflow_request(
    app: &Router,
    verb: Method,
    path: &str,
    user: &str,
    body: Option<Value>,
) -> anyhow::Result<Value> {
    let response = call(
        app,
        verb.clone(),
        &format!("/api/v1/{path}"),
        Some(&bearer(user)),
        body,
        &[],
    )
    .await?;
    ensure!(
        response.status.is_success(),
        "{verb} {path}: {} {}",
        response.status,
        response.body
    );
    Ok(response.body)
}
async fn org_membership(
    accounts: &Accounts,
    user: &Account,
    token: &str,
    team: &str,
    member: bool,
    admin: bool,
    priority: u8,
) {
    let groups = if member {
        vec![format!("team:{team}")]
    } else {
        vec![]
    };
    let targets = if member {
        vec![json!({"type":"team","id":team,"org_id":"studio","name":"Design"})]
    } else {
        vec![]
    };
    Mock::given(method("GET")).and(path("/v1/integrations/commit/me")).and(header("authorization",bearer(token)))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"account_uuid":user.uuid,"organizations":[{"org_id":"studio","name":"Studio","capabilities":{"admin":admin}}],"groups":groups,"share_targets":targets})))
        .with_priority(priority).mount(&accounts.server).await;
}

#[tokio::test]
async fn boards_connect_teams_contacts_and_cross_project_work() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let owner = Account::carbon("board-owner");
    let member = Account::silicon("design-agent", &owner);
    let peer = Account::carbon("board-peer");
    let uninvited = Account::carbon("board-trusted");
    let accounts = Accounts::start(&[&owner, &member, &peer, &uninvited]).await;
    let app = test_router(&pool, &accounts, "", false, true)?;
    let (admin, worker, other) = (
        accounts.token(&owner),
        accounts.token(&member),
        accounts.token(&peer),
    );
    let team = format!("studio/design-{}", new_uuid());
    let group = format!("team:{team}");
    for (person, token, is_member, is_admin) in [
        (&owner, &admin, true, true),
        (&member, &worker, true, false),
        (&peer, &other, false, false),
    ] {
        accounts.userinfo(token, person).await;
        org_membership(&accounts, person, token, &team, is_member, is_admin, 5).await;
    }
    let boards = workflow_request(&app, Method::GET, "boards", &admin, None).await?;
    let home = boards["items"]
        .as_array()
        .context("board list")?
        .iter()
        .find(|r| r["home_team"] == group)
        .context("default team board")?["id"]
        .as_str()
        .context("id")?;
    let home_path = format!("boards/{home}");
    let root = workflow_request(&app, Method::GET, &home_path, &admin, None).await?;
    ensure!(root["role"] == "admin" && root["categories"][0]["name"] == "Design");
    workflow_request(&app,Method::PATCH,&home_path,&admin,Some(json!({"action":"category_delete","category_id":root["categories"][0]["id"],"revision":1}))).await?;
    workflow_request(&app, Method::GET, "boards", &admin, None).await?;
    ensure!(
        workflow_request(&app, Method::GET, &home_path, &admin, None).await?["categories"]
            == json!([])
    );
    let child = workflow_request(
        &app,
        Method::POST,
        "boards",
        &admin,
        Some(json!({"name":"Review","parent_id":home})),
    )
    .await?;
    let board = child["id"].as_str().context("child")?;
    let board_path = format!("boards/{board}");
    ensure!(
        workflow_request(&app, Method::GET, &board_path, &worker, None).await?["role"] == "member"
    );
    let denied = call(
        &app,
        Method::POST,
        "/api/v1/boards",
        Some(&bearer(&worker)),
        Some(json!({"name":"Denied","parent_id":board})),
        &[],
    )
    .await?;
    ensure!(denied.status == StatusCode::FORBIDDEN);
    let private = call(
        &app,
        Method::GET,
        &format!("/api/v1/{board_path}"),
        Some(&bearer(&other)),
        None,
        &[],
    )
    .await?;
    ensure!(private.status == StatusCode::NOT_FOUND);
    workflow_request(
        &app,
        Method::PATCH,
        &board_path,
        &admin,
        Some(json!({"revision":1,"action":"settings","progress_mode":"time"})),
    )
    .await?;
    let a=workflow_request(&app,Method::POST,"projects",&admin,Some(json!({"name":"First project","board_id":board,"private":true,"team_ids":[group],"categories":["Research","Design"]}))).await?;
    let b = workflow_request(
        &app,
        Method::POST,
        "projects",
        &admin,
        Some(json!({"name":"Second project","board_id":board,"private":true})),
    )
    .await?;
    let project = a["id"].as_str().context("project")?;
    let task=workflow_request(&app,Method::POST,&format!("projects/{project}/tasks"),&admin,Some(json!({"title":"Design handoff","assigned_team":group,"ideal_minutes":100,"progress":50,"status":"in_progress"}))).await?;
    ensure!(task["assigned_team"] == group && task["ideal_minutes"] == 100);
    let todo=workflow_request(&app,Method::POST,"todos",&admin,Some(json!({"title":"Ready","assigned_to":owner.id,"board_id":board,"status":"completed","progress":100,"ideal_minutes":25,"categories":["Design","Ready"]}))).await?;
    let todo2 = workflow_request(
        &app,
        Method::POST,
        "todos",
        &admin,
        Some(json!({"title":"Another item","assigned_to":owner.id})),
    )
    .await?;
    let links = json!({"todo_ids":[todo["id"],todo2["id"]],"project_ids":[a["id"],b["id"]]});
    workflow_request(
        &app,
        Method::PUT,
        "project-links",
        &admin,
        Some(links.clone()),
    )
    .await?;
    workflow_request(
        &app,
        Method::PUT,
        "project-links",
        &admin,
        Some(links.clone()),
    )
    .await?;
    for item in [&todo, &todo2] {
        let saved = workflow_request(
            &app,
            Method::GET,
            &format!("todos/{}", item["id"].as_str().context("todo ID")?),
            &admin,
            None,
        )
        .await?;
        ensure!(
            saved["project_ids"]
                .as_array()
                .context("project IDs")?
                .len()
                == 2
        );
    }
    let aggregate = workflow_request(
        &app,
        Method::GET,
        &format!("work?board_id={board}"),
        &admin,
        None,
    )
    .await?;
    ensure!(
        aggregate["summary"]["total"] == 3 && aggregate["summary"]["percent"] == 60,
        "{aggregate}"
    );
    let active = workflow_request(
        &app,
        Method::GET,
        "work?mine=true&status=active",
        &worker,
        None,
    )
    .await?;
    ensure!(
        active["items"]
            .as_array()
            .context("active work")?
            .iter()
            .any(|w| w["id"] == task["id"])
    );
    let unauthorized = call(
        &app,
        Method::PUT,
        "/api/v1/project-links",
        Some(&bearer(&other)),
        Some(links),
        &[],
    )
    .await?;
    ensure!(!unauthorized.status.is_success());
    let invited = workflow_request(
        &app,
        Method::PATCH,
        &board_path,
        &admin,
        Some(json!({"revision":2,"action":"invite","subject":peer.id,"role":"member"})),
    )
    .await?;
    ensure!(invited["revision"] == 3);
    workflow_request(
        &app,
        Method::PATCH,
        &board_path,
        &admin,
        Some(json!({"revision":3,"action":"invite","subject":peer.id,"role":"member"})),
    )
    .await?;
    ensure!(
        workflow_request(&app, Method::GET, &board_path, &other, None).await?["role"] == "member"
    );
    let claim_path = format!(
        "projects/{project}/tasks/{}/claim",
        task["id"].as_str().context("task ID")?
    );
    let outside_claim = call(
        &app,
        Method::POST,
        &format!("/api/v1/{claim_path}"),
        Some(&bearer(&other)),
        None,
        &[],
    )
    .await?;
    ensure!(outside_claim.status == StatusCode::FORBIDDEN);
    let claimed = workflow_request(&app, Method::POST, &claim_path, &worker, None).await?;
    let linked = workflow_request(
        &app,
        Method::GET,
        &format!(
            "todos/{}",
            claimed["todo_id"].as_str().context("claimed todo")?
        ),
        &worker,
        None,
    )
    .await?;
    ensure!(
        linked["ideal_minutes"] == 100
            && linked["progress"] == 50
            && linked["assigned_to"]["id"] == member.id
    );
    let still_counted_once = workflow_request(
        &app,
        Method::GET,
        &format!("work?board_id={board}"),
        &admin,
        None,
    )
    .await?;
    ensure!(
        still_counted_once["summary"]["total"] == 3
            && still_counted_once["summary"]["percent"] == 60
    );
    let contact_photo = uuid::Uuid::new_v4();
    let contacts = vec![
        json!({"uuid":peer.uuid,"account":peer.summary(),"name":"Marigold","photo_id":contact_photo,"trust":2}),
        json!({"uuid":uninvited.uuid,"account":uninvited.summary(),"name":"Mariana","trust":250}),
    ];
    for (scope, token) in [
        ("contacts.read", "sap_contact_read"),
        ("contacts.write", "sap_contact_write"),
    ] {
        Mock::given(method("POST"))
            .and(path("/v1/proofs/user-verification"))
            .and(header("authorization", basic()))
            .and(wiremock::matchers::body_partial_json(
                json!({"subject_token":admin,"receiving_app":"silicon-contacts","scopes":[scope]}),
            ))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({"proof_token":token})))
            .mount(&accounts.server)
            .await;
    }
    for (url, data) in [
        ("/v1/me".to_owned(), json!({"account":owner.summary()})),
        ("/v1/relationships".into(), json!({"items":[]})),
        ("/v1/contacts".into(), json!({"items":contacts,"total":2})),
        (format!("/v1/contacts/{}", peer.uuid), contacts[0].clone()),
        ("/v1/lookup".into(), peer.summary()),
    ] {
        Mock::given(method("GET"))
            .and(path(url))
            .and(header("authorization", "Proof sap_contact_read"))
            .respond_with(ResponseTemplate::new(200).set_body_json(data))
            .mount(&accounts.server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path("/v1/contacts"))
        .and(header("authorization", "Proof sap_contact_write"))
        .and(wiremock::matchers::body_partial_json(
            json!({"id":peer.uuid,"name":"Marigold","trust":120,"photo_id":contact_photo}),
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"uuid":peer.uuid,"trust":120})),
        )
        .expect(1)
        .mount(&accounts.server)
        .await;
    workflow_request(
        &app,
        Method::PUT,
        "contacts/connection",
        &admin,
        Some(json!({"enabled":true})),
    )
    .await?;
    let suggestions = workflow_request(&app, Method::GET, "people?q=mri", &admin, None).await?;
    ensure!(
        suggestions["items"][0]["uuid"] == peer.uuid
            && suggestions["items"][0]["sent"] == 1
            && suggestions["items"][1]["uuid"] == uninvited.uuid,
        "{suggestions}"
    );
    let saved = workflow_request(
        &app,
        Method::GET,
        &format!("people/resolve?id={}", peer.id),
        &admin,
        None,
    )
    .await?;
    ensure!(
        saved["display_name"] == "Marigold"
            && saved["pfp_url"] == format!("/api/v1/contacts/photos/{contact_photo}")
    );
    // Several at once: the same answer for each, one check and one proof for all of them.
    let asked = async || {
        let requests = accounts.server.received_requests().await;
        let count = |path: &str| {
            requests
                .iter()
                .flatten()
                .filter(|request| request.url.path() == path)
                .count()
        };
        (
            count("/v1/oauth/introspect"),
            count("/v1/proofs/user-verification"),
        )
    };
    let before = asked().await;
    let several = workflow_request(
        &app,
        Method::POST,
        "people/resolve",
        &admin,
        Some(json!({"ids":[peer.id, format!(" {} ", peer.uuid), "c:nobody-has-this-id", "no id"]})),
    )
    .await?;
    ensure!(
        several
            == json!({
                "people": {&peer.id: saved, &peer.uuid: saved},
                "not_found": ["c:nobody-has-this-id", "no id"],
            }),
        "{several}"
    );
    ensure!(asked().await == (before.0 + 1, before.1 + 1));
    for ids in [json!([]), json!([peer.id, " "]), json!(vec!["c:ada"; 101])] {
        let refused = call(
            &app,
            Method::POST,
            "/api/v1/people/resolve",
            Some(&bearer(&admin)),
            Some(json!({ "ids": ids })),
            &[],
        )
        .await?;
        ensure!(
            refused.status == StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            refused.body
        );
    }
    workflow_request(
        &app,
        Method::POST,
        "contacts",
        &admin,
        Some(json!({"id":peer.id,"name":"Marigold","trust":120})),
    )
    .await?;
    workflow_request(
        &app,
        Method::PUT,
        "contacts/connection",
        &admin,
        Some(json!({"enabled":false})),
    )
    .await?;
    let disconnected = workflow_request(&app, Method::GET, "people?q=mri", &admin, None).await?;
    ensure!(disconnected["total"] == 0);
    org_membership(&accounts, &member, &worker, &team, false, false, 1).await;
    ensure!(
        call(
            &app,
            Method::GET,
            &format!("/api/v1/{board_path}"),
            Some(&bearer(&worker)),
            None,
            &[]
        )
        .await?
        .status
            == StatusCode::NOT_FOUND
    );
    Ok(())
}

#[tokio::test]
async fn ordinary_reads_require_live_access_tokens_for_commit() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let user = Account::carbon("interface-identity");
    let accounts = Accounts::start(&[&user]).await;
    let app = router(&pool, &accounts, "", false)?;
    for (active, client, kind) in [
        (false, "commit", "access_token"),
        (true, "another-app", "access_token"),
        (true, "commit", "refresh_token"),
    ] {
        let token = accounts.token_with(&user, |claims| claims["jti"] = json!(new_uuid()));
        accounts.userinfo(&token, &user).await;
        Mock::given(method("POST"))
            .and(path("/v1/oauth/introspect"))
            .and(header("authorization", basic()))
            .and(body_string_contains(&token))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"active":active,"client_id":client,"token_type":kind})),
            )
            .mount(&accounts.server)
            .await;
        let reply = call(
            &app,
            Method::GET,
            "/api/v1/me",
            Some(&bearer(&token)),
            None,
            &[],
        )
        .await?;
        ensure!(reply.status == StatusCode::UNAUTHORIZED, "{}", reply.body);
    }
    Ok(())
}

#[tokio::test]
async fn invitations_rank_by_two_sent_plus_received_then_recency() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let owner = Account::carbon("ranking-owner");
    let outgoing = Account::carbon("ranking-outgoing");
    let incoming = Account::carbon("ranking-incoming");
    let recent = Account::carbon("ranking-latest");
    let accounts = Accounts::start(&[&owner, &outgoing, &incoming, &recent]).await;
    let app = router(&pool, &accounts, "", false)?;
    let (subject, out_token, in_token, recent_token) = (
        accounts.token(&owner),
        accounts.token(&outgoing),
        accounts.token(&incoming),
        accounts.token(&recent),
    );
    for (user, token) in [
        (&owner, &subject),
        (&outgoing, &out_token),
        (&incoming, &in_token),
        (&recent, &recent_token),
    ] {
        accounts.userinfo(token, user).await;
    }
    let invite = async |from: &str, to: &str| -> anyhow::Result<()> {
        let board = workflow_request(
            &app,
            Method::POST,
            "boards",
            from,
            Some(json!({"name":"Ranking fixture"})),
        )
        .await?;
        workflow_request(
            &app,
            Method::PATCH,
            &format!("boards/{}", board["id"].as_str().context("board ID")?),
            from,
            Some(json!({"revision":1,"action":"invite","subject":to,"role":"member"})),
        )
        .await?;
        Ok(())
    };
    invite(&subject, &outgoing.id).await?;
    invite(&in_token, &owner.id).await?;
    invite(&in_token, &owner.id).await?;
    invite(&recent_token, &owner.id).await?;
    let tied = workflow_request(&app, Method::GET, "people", &subject, None).await?;
    let items = tied["items"].as_array().context("suggestions")?;
    ensure!(
        items.len() == 3
            && items[0]["uuid"] == incoming.uuid
            && items[0]["received"] == 2
            && items[1]["uuid"] == outgoing.uuid
            && items[1]["sent"] == 1
            && items[2]["uuid"] == recent.uuid,
        "{tied}"
    );
    invite(&subject, &outgoing.id).await?;
    let highest = workflow_request(&app, Method::GET, "people", &subject, None).await?;
    ensure!(highest["items"][0]["uuid"] == outgoing.uuid && highest["items"][0]["sent"] == 2);
    Ok(())
}

#[tokio::test]
async fn saved_photo_links_are_translated_when_read_and_never_rewritten() -> anyhow::Result<()> {
    const SAVED: &str = "https://accounts.teamofsilicons.com/v1/photos/";
    const CURRENT: &str = "https://backend.accounts.teamofsilicons.com/v1/photos/";
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let ada = Account::carbon("photo-ada");
    let scout = Account::silicon("photo-scout", &ada);
    let accounts = Accounts::start(&[&ada, &scout]).await;
    let app = router(&pool, &accounts, "", false)?;
    let (ada_token, scout_token) = (accounts.token(&ada), accounts.token(&scout));
    for (account, token) in [(&ada, &ada_token), (&scout, &scout_token)] {
        accounts.userinfo(token, account).await;
        workflow_request(&app, Method::GET, "me", token, None).await?;
        sqlx::query("UPDATE commit.accounts SET pfp_url = $2 || uuid || '.png' WHERE uuid = $1")
            .bind(&account.uuid)
            .bind(SAVED)
            .execute(&pool)
            .await?;
    }

    let me = workflow_request(&app, Method::GET, "me", &ada_token, None).await?;
    ensure!(
        me["pfp_url"] == format!("{CURRENT}{}.png", ada.uuid),
        "{me}"
    );
    let people = workflow_request(&app, Method::GET, "people", &ada_token, None).await?;
    let suggested = people["items"]
        .as_array()
        .context("suggestions")?
        .iter()
        .find(|person| person["uuid"] == scout.uuid)
        .context("the Silicon is suggested to its custodian")?;
    ensure!(
        suggested["pfp_url"] == format!("{CURRENT}{}.png", scout.uuid),
        "{suggested}"
    );

    // Not even a refresh from Silicon Accounts that carries no photo saves the translated link.
    sqlx::query("UPDATE commit.accounts SET refreshed_at = 'epoch' WHERE uuid = $1")
        .bind(&ada.uuid)
        .execute(&pool)
        .await?;
    let refreshed = workflow_request(&app, Method::GET, "me", &ada_token, None).await?;
    ensure!(refreshed["pfp_url"] == me["pfp_url"], "{refreshed}");
    for account in [&ada, &scout] {
        let saved: String =
            sqlx::query_scalar("SELECT pfp_url FROM commit.accounts WHERE uuid = $1")
                .bind(&account.uuid)
                .fetch_one(&pool)
                .await?;
        ensure!(saved == format!("{SAVED}{}.png", account.uuid), "{saved}");
    }
    Ok(())
}

#[tokio::test]
async fn token_checks_distinguish_an_unavailable_provider_from_a_sign_out() -> anyhow::Result<()> {
    let Some(pool) = test_pool().await? else {
        return Ok(());
    };
    let user = Account::carbon("checks");
    let accounts = Accounts::start(&[&user]).await;
    let app = router(&pool, &accounts, "", false)?;
    let token = accounts.token(&user);
    accounts.userinfo(&token, &user).await;
    let auth = bearer(&token);
    let get = async |uri: &str| call(&app, Method::GET, uri, Some(&auth), None, &[]).await;
    ensure!(get("/api/v1/me").await?.status == StatusCode::OK);
    Mock::given(method("POST"))
        .and(path("/v1/oauth/introspect"))
        .respond_with(ResponseTemplate::new(503))
        .with_priority(1)
        .mount(&accounts.server)
        .await;
    ensure!(get("/api/v1/me").await?.status == StatusCode::OK);
    for path in [
        "/api/v1/people",
        "/api/v1/boards",
        "/api/v1/contacts",
        "/api/v1/organizations",
    ] {
        ensure!(
            get(path).await?.status == StatusCode::SERVICE_UNAVAILABLE,
            "{path}"
        );
    }
    let fresh = accounts.token_with(&user, |c| c["jti"] = json!(new_uuid()));
    let reply = call(
        &app,
        Method::GET,
        "/api/v1/me",
        Some(&bearer(&fresh)),
        None,
        &[],
    )
    .await?;
    ensure!(
        reply.status == StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        reply.body
    );
    Ok(())
}
