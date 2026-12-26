//! Cross-platform graceful-shutdown signal handling.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Whether this process was asked to stop: `/readyz` then answers 503 and no new work starts.
#[derive(Clone, Debug, Default)]
pub struct Stopping(Arc<AtomicBool>);

impl Stopping {
    /// Marks the process as stopping. There is no way back.
    pub fn begin(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// True from the moment the process was asked to stop.
    #[must_use]
    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Resolves after SIGINT or SIGTERM asks the process to stop.
pub async fn signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let terminate = signal(SignalKind::terminate());
        if let Ok(mut terminate) = terminate {
            tokio::select! {
                result = tokio::signal::ctrl_c() => {
                    if let Err(error) = result {
                        tracing::error!(%error, "failed to install SIGINT handler");
                    }
                }
                _ = terminate.recv() => {}
            }
            return;
        }
    }

    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::error!(%error, "failed to wait for shutdown signal");
    }
}
