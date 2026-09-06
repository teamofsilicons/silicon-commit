//! Application use cases and external-service ports.

use crate::{application::ports::ProviderError, error::AppError};

pub mod authorization;
pub mod idempotency;
pub mod notifications;
pub mod ports;
pub mod projects;
pub mod todos;

/// Maps a redacted platform dependency failure to Commit's stable API error.
pub(crate) fn map_provider_error(error: ProviderError) -> AppError {
    match error {
        ProviderError::Unauthenticated => AppError::Unauthenticated,
        ProviderError::Forbidden => AppError::Forbidden,
        ProviderError::NotFound => AppError::NotFound,
        ProviderError::Conflict => AppError::Conflict {
            code: "provider_conflict".into(),
        },
        ProviderError::RateLimited { retry_after } => AppError::RateLimited {
            retry_after_seconds: retry_after.map_or(1, |duration| duration.as_secs().max(1)),
        },
        ProviderError::InvalidResponse => AppError::BadGateway,
        ProviderError::Unavailable => AppError::ProviderUnavailable,
    }
}
