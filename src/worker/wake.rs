//! When the worker looks into the queues: at once when something was added, when the next waiting
//! delivery is due, and now and then in any case.

use std::{sync::Arc, time::Duration};

use sqlx::{PgPool, postgres::PgListener};
use tokio::{
    sync::Notify,
    time::{Instant, sleep, sleep_until, timeout},
};
use tracing::{info, warn};

/// What the database calls when a webhook event or an email was added (migration 0039).
const CHANNEL: &str = "commit_worker";
/// The longest rest. Finds what a lost connection, or a worker that disappeared, left behind.
const LONGEST_REST: Duration = Duration::from_secs(30);
/// Pause before the next try to listen.
const LISTEN_AGAIN_AFTER: Duration = Duration::from_secs(5);
/// A connection can disappear without a word: how often it is asked, and how long it may take.
const ASK_AFTER: Duration = Duration::from_mins(5);
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// Returns at `at`, or earlier when something was added.
pub(super) async fn next_look(at: Instant, added: &Notify) {
    tokio::select! {
        () = sleep_until(at) => {}
        () = added.notified() => {}
    }
}

/// How long the worker may rest after it sent everything that was due. `shortest` keeps it from
/// asking all the time about something it cannot send yet, such as an email another worker is
/// sending right now.
pub(super) async fn rest(pool: &PgPool, shortest: Duration) -> Result<Duration, sqlx::Error> {
    let due = sqlx::query_scalar("SELECT commit.next_delivery_in()")
        .fetch_one(pool)
        .await?;
    Ok(rest_until(due, shortest))
}

fn rest_until(due: Option<f64>, shortest: Duration) -> Duration {
    let longest = LONGEST_REST.max(shortest);
    due.map_or(longest, |seconds| {
        Duration::try_from_secs_f64(seconds.max(0.0))
            .unwrap_or(longest)
            .clamp(shortest, longest)
    })
}

/// Tells `added` about everything that is added to the queues, over a connection of its own. While
/// that connection is lost the worker still looks after [`LONGEST_REST`].
pub(super) async fn listen(pool: PgPool, added: Arc<Notify>) {
    while let Err(error) = listen_once(&pool, &added).await {
        if pool.is_closed() {
            break;
        }
        warn!(%error, "cannot hear about new deliveries; looking for them every 30 seconds");
        sleep(LISTEN_AGAIN_AFTER).await;
    }
}

async fn listen_once(pool: &PgPool, added: &Notify) -> Result<(), sqlx::Error> {
    let mut listener = PgListener::connect_with(pool).await?;
    listener.listen(CHANNEL).await?;
    // Something may have been added before this connection listened.
    added.notify_one();
    loop {
        match timeout(ASK_AFTER, listener.try_recv()).await {
            Ok(Ok(Some(_))) => added.notify_one(),
            Ok(Ok(None)) => {
                info!("the connection that hears about new deliveries was lost and made again");
                added.notify_one();
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                timeout(
                    ANSWER_WITHIN,
                    sqlx::query("SELECT 1").execute(&mut listener),
                )
                .await
                .map_err(|_| sqlx::Error::PoolTimedOut)??;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::{
        sync::Notify,
        time::{Instant, timeout},
    };

    use super::{next_look, rest_until};

    #[test]
    fn rests_until_something_is_due_but_never_too_long_or_too_short() {
        let second = Duration::from_secs(1);
        assert_eq!(rest_until(None, second), Duration::from_secs(30));
        assert_eq!(rest_until(Some(-90.0), second), second);
        assert_eq!(rest_until(Some(0.2), second), second);
        assert_eq!(rest_until(Some(7.5), second), Duration::from_millis(7_500));
        assert_eq!(rest_until(Some(300.0), second), Duration::from_secs(30));
        assert_eq!(rest_until(Some(f64::MAX), second), Duration::from_secs(30));
        // Somebody who set a long pause keeps it.
        let minute = Duration::from_mins(1);
        assert_eq!(rest_until(None, minute), minute);
    }

    #[tokio::test]
    async fn something_added_while_nobody_waited_is_not_forgotten() {
        let added = Notify::new();
        added.notify_one();
        let later = Instant::now() + Duration::from_mins(5);
        let looked = timeout(Duration::from_secs(5), next_look(later, &added)).await;
        assert!(looked.is_ok());
    }
}
