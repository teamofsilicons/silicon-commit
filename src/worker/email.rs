//! Bounded durable Postmark delivery; messages no longer allowed are suppressed in SQL.
use crate::config::EmailSettings;
use secrecy::ExposeSecret as _;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::time::Duration;
/// Processes one queued message without logging addresses, content or secrets.
///
/// The row stays locked until the result is committed, so no other worker sends it meanwhile.
/// If this process is killed after Postmark accepted the message, the next worker sends it again.
pub(super) async fn process_once(pool: &PgPool, settings: &EmailSettings) -> anyhow::Result<usize> {
    let mut tx = pool.begin().await?;
    let job: Option<Value> = sqlx::query_scalar("SELECT commit.claim_email()")
        .fetch_optional(&mut *tx)
        .await?;
    let Some(job) = job else {
        return Ok(0);
    };
    if job["simulated"] == true {
        tx.commit().await?;
        return Ok(1);
    }
    let id: uuid::Uuid = job["id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("invalid email job"))?
        .parse()?;
    let delivered = if let Some(token) = &settings.token {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let response=http.post(settings.endpoint.clone()).header("X-Postmark-Server-Token",token.expose_secret()).header("Accept","application/json").json(&json!({"From":"commit@teamofsilicons.com","To":job["recipient"],"Subject":job["subject"],"TextBody":job["body"],"MessageStream":"outbound","TrackOpens":false,"TrackLinks":"None","Metadata":{"commit_job_id":id.to_string()}})).send().await;
        match response {
            Ok(r) if r.status().is_success() => {
                r.json::<Value>().await.is_ok_and(|v| v["ErrorCode"] == 0)
            }
            _ => false,
        }
    } else {
        false
    };
    sqlx::query("UPDATE commit.email_jobs SET attempts=attempts+1,status=CASE WHEN $2 THEN 'delivered' WHEN attempts>=11 THEN 'failed' ELSE 'pending' END,next_attempt_at=clock_timestamp()+interval '5 minutes' WHERE id=$1").bind(id).bind(delivered).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(1)
}
