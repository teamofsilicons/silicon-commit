//! Durable notification and retention workers.

use std::{net::SocketAddr, num::NonZeroUsize, sync::Arc};

use sqlx::PgPool;
use tokio::{
    net::TcpListener,
    task::{JoinError, JoinSet},
    time::{Instant, MissedTickBehavior, interval, timeout_at},
};
use tracing::{error, info, warn};

use crate::{
    config::{EmailSettings, RuntimeProfile, Settings},
    health,
    infrastructure::{clients::webhook::WebhookClient, postgres},
    shutdown::{self, Stopping},
};

mod email;
pub mod outbox;
pub mod retention;

/// Connections kept free of deliveries: one records results or sends email, one deletes old
/// data or answers `/readyz`.
const RESERVED_CONNECTIONS: u32 = 2;

/// How many webhooks one worker calls at once. Each keeps a database connection until the
/// receiver answered, so that access cannot be withdrawn in between. More of them than free
/// connections would wait, time out and count as failed although nobody was called.
fn deliveries_at_once(configured: NonZeroUsize, max_connections: u32) -> NonZeroUsize {
    let free = max_connections.saturating_sub(RESERVED_CONNECTIONS);
    usize::try_from(free)
        .ok()
        .and_then(NonZeroUsize::new)
        .map_or(NonZeroUsize::MIN, |free| configured.min(free))
}

/// Runs notification delivery and retention maintenance until shutdown.
///
/// # Errors
///
/// Returns an error when required dependencies cannot initialize. Individual
/// polling failures are logged and retried without terminating the worker.
pub async fn run(settings: Settings) -> anyhow::Result<()> {
    anyhow::ensure!(
        settings.runtime_profile == RuntimeProfile::Worker,
        "settings were not loaded for the worker process"
    );
    let email = settings
        .email
        .clone()
        .ok_or_else(|| anyhow::anyhow!("the worker needs its email settings"))?;
    if email.token.is_none() {
        warn!(
            "COMMIT_POSTMARK_SERVER_TOKEN is not set: no email leaves, and waiting ones are given up after some tries"
        );
    }
    let mut policy = settings.worker.clone();
    policy.delivery_concurrency = deliveries_at_once(
        policy.delivery_concurrency,
        settings.database.max_connections.get(),
    );
    if policy.delivery_concurrency < settings.worker.delivery_concurrency {
        warn!(
            configured = settings.worker.delivery_concurrency,
            used = policy.delivery_concurrency,
            "COMMIT_WORKER_DELIVERY_CONCURRENCY does not fit into COMMIT_DATABASE_MAX_CONNECTIONS"
        );
    }
    let pool = postgres::connect(&settings.database, "commit-worker").await?;
    let integrations = &settings.integrations;
    let webhook = WebhookClient::new(
        integrations.connect_timeout,
        integrations.request_timeout,
        integrations.max_response_bytes,
    )?;
    let stopping = Stopping::default();
    if let Some(address) = settings.worker.health_addr {
        answer_health(address, pool.clone(), stopping.clone()).await?;
    }
    let deliveries = Deliveries {
        processor: outbox::OutboxProcessor::new(pool.clone(), Arc::new(webhook), policy.clone()),
        at_once: policy.delivery_concurrency.min(policy.batch_size).get(),
        per_poll: policy.batch_size.get(),
        pool: pool.clone(),
        email,
        stopping: stopping.clone(),
    };
    let retention_policy = retention::RetentionPolicy::from(&settings.worker);
    let mut poll = interval(settings.worker.poll_interval);
    poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut maintenance = interval(settings.worker.maintenance_interval);
    maintenance.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // Do not make every fresh replica run retention immediately.
    maintenance.tick().await;
    let shutdown = shutdown::signal();
    tokio::pin!(shutdown);
    let mut outbox_jobs = JoinSet::new();
    let mut retention_jobs = JoinSet::new();

    info!("Silicon Commit worker started");
    let deadline = loop {
        tokio::select! {
            biased;
            () = &mut shutdown => {
                stopping.begin();
                info!("shutdown requested; draining worker jobs");
                break Instant::now() + settings.server.shutdown_timeout;
            }
            _ = poll.tick(), if outbox_jobs.is_empty() => {
                outbox_jobs.spawn(deliveries.clone().run());
            }
            result = outbox_jobs.join_next(), if !outbox_jobs.is_empty() => {
                if let Some(result) = result {
                    log_outbox_result(result);
                }
            }
            _ = maintenance.tick(), if retention_jobs.is_empty() => {
                let maintenance_pool = pool.clone();
                let stopping = stopping.clone();
                retention_jobs.spawn(async move {
                    retention::run_cycle(&maintenance_pool, retention_policy, &stopping).await
                });
            }
            result = retention_jobs.join_next(), if !retention_jobs.is_empty() => {
                if let Some(result) = result {
                    log_retention_result(result);
                }
            }
        }
    };

    if !drain_in_flight(&mut outbox_jobs, &mut retention_jobs, deadline).await {
        let outbox_job_count = outbox_jobs.len();
        let retention_job_count = retention_jobs.len();
        warn!(
            outbox_job_count,
            retention_job_count,
            "worker shutdown deadline exceeded; canceling jobs; leased outbox events will be recovered after lease expiration"
        );
        outbox_jobs.abort_all();
        retention_jobs.abort_all();
    }
    // Dropping a timed-out JoinSet requests cancellation without extending the
    // configured shutdown deadline. Any claimed outbox rows remain protected
    // by their finite leases and become eligible for recovery by another
    // worker after lease expiry.
    drop(outbox_jobs);
    drop(retention_jobs);
    let _ = timeout_at(deadline, pool.close()).await;
    info!("Silicon Commit worker stopped");
    Ok(())
}

/// Answers `/healthz` and `/readyz` beside the work, until the process ends.
async fn answer_health(
    address: SocketAddr,
    pool: PgPool,
    stopping: Stopping,
) -> anyhow::Result<()> {
    let listener = TcpListener::bind(address).await?;
    let local_addr = listener.local_addr()?;
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, health::routes::<()>(pool, stopping)).await {
            error!(%error, "worker health listener failed");
        }
    });
    info!(%local_addr, "Silicon Commit worker answers its health addresses");
    Ok(())
}

/// What one poll sends: queued webhooks, a few at a time, and queued emails.
#[derive(Clone)]
struct Deliveries {
    processor: outbox::OutboxProcessor,
    at_once: usize,
    per_poll: usize,
    pool: PgPool,
    email: EmailSettings,
    stopping: Stopping,
}

impl Deliveries {
    /// Works until nothing is due, the poll's share is done or the process stops. What was
    /// begun is finished and recorded: an email is sent once unless the process is killed
    /// between Postmark's answer and the commit.
    async fn run(self) -> anyhow::Result<usize> {
        let mut total = 0;
        while !self.stopping.is_set() && total < self.per_poll {
            let webhooks = self.processor.process_once().await?;
            let emails = if self.stopping.is_set() {
                0
            } else {
                email::process_once(&self.pool, &self.email).await?
            };
            total += webhooks + emails;
            if webhooks < self.at_once && emails == 0 {
                break;
            }
        }
        Ok(total)
    }
}

fn log_outbox_result(result: Result<anyhow::Result<usize>, JoinError>) {
    match result {
        Ok(Ok(count)) if count > 0 => info!(event_count = count, "processed outbox batch"),
        Ok(Ok(_)) => {}
        Ok(Err(error)) => error!(error = ?error, "outbox poll failed"),
        Err(error) => error!(error = ?error, "outbox poll task failed"),
    }
}

fn log_retention_result(
    result: Result<anyhow::Result<retention::RetentionCycleReport>, JoinError>,
) {
    match result {
        Ok(Ok(report)) if report.pass_budget_exhausted => {
            warn!(?report, "retention cycle reached its pass budget");
        }
        Ok(Ok(report)) => info!(?report, "retention cycle completed"),
        Ok(Err(error)) => error!(error = ?error, "retention cycle failed"),
        Err(error) => error!(error = ?error, "retention cycle task failed"),
    }
}

async fn drain_in_flight(
    outbox_jobs: &mut JoinSet<anyhow::Result<usize>>,
    retention_jobs: &mut JoinSet<anyhow::Result<retention::RetentionCycleReport>>,
    deadline: Instant,
) -> bool {
    timeout_at(deadline, async {
        while !outbox_jobs.is_empty() || !retention_jobs.is_empty() {
            tokio::select! {
                result = outbox_jobs.join_next(), if !outbox_jobs.is_empty() => {
                    if let Some(result) = result {
                        log_outbox_result(result);
                    }
                }
                result = retention_jobs.join_next(), if !retention_jobs.is_empty() => {
                    if let Some(result) = result {
                        log_retention_result(result);
                    }
                }
            }
        }
    })
    .await
    .is_ok()
}

#[cfg(test)]
mod tests {
    use std::{future::pending, num::NonZeroUsize, time::Duration};

    use tokio::{sync::oneshot, task::JoinSet, time::Instant};

    use super::{deliveries_at_once, drain_in_flight, retention};

    #[test]
    fn deliveries_leave_connections_for_the_rest_of_the_worker() {
        let used = |configured: usize, connections| {
            deliveries_at_once(
                NonZeroUsize::new(configured).unwrap_or(NonZeroUsize::MIN),
                connections,
            )
            .get()
        };
        assert_eq!(used(3, 5), 3);
        assert_eq!(used(16, 5), 3);
        assert_eq!(used(16, 40), 16);
        assert_eq!(used(16, 2), 1);
        assert_eq!(used(1, 5), 1);
    }

    struct DropNotice(Option<oneshot::Sender<()>>);

    impl Drop for DropNotice {
        fn drop(&mut self) {
            if let Some(sender) = self.0.take() {
                let _ = sender.send(());
            }
        }
    }

    #[tokio::test]
    async fn shutdown_deadline_cancels_an_in_flight_outbox_batch() {
        let (started_sender, started_receiver) = oneshot::channel();
        let (dropped_sender, dropped_receiver) = oneshot::channel();
        let mut outbox_jobs = JoinSet::new();
        let mut retention_jobs: JoinSet<anyhow::Result<retention::RetentionCycleReport>> =
            JoinSet::new();

        outbox_jobs.spawn(async move {
            let _drop_notice = DropNotice(Some(dropped_sender));
            let _ = started_sender.send(());
            pending::<()>().await;
            Ok(0)
        });
        started_receiver
            .await
            .unwrap_or_else(|_| panic!("outbox test task stopped before it started"));

        assert!(!drain_in_flight(&mut outbox_jobs, &mut retention_jobs, Instant::now()).await);

        outbox_jobs.abort_all();
        drop(outbox_jobs);
        dropped_receiver
            .await
            .unwrap_or_else(|_| panic!("outbox test task was not canceled"));
    }

    #[tokio::test]
    async fn graceful_shutdown_allows_an_in_flight_batch_to_finish() {
        let mut outbox_jobs = JoinSet::new();
        let mut retention_jobs: JoinSet<anyhow::Result<retention::RetentionCycleReport>> =
            JoinSet::new();
        outbox_jobs.spawn(async { Ok(1) });

        assert!(
            drain_in_flight(
                &mut outbox_jobs,
                &mut retention_jobs,
                Instant::now() + Duration::from_secs(1),
            )
            .await
        );
        assert!(outbox_jobs.is_empty());
    }
}
