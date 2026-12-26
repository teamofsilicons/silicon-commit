//! Every Team of Silicons address Commit's Rust code uses: the API, the worker, this client
//! and the CLI. No other Rust file spells one out.
//!
//! * `<app>.teamofsilicons.com` is an app's pages: links a person opens.
//! * `backend.<app>.teamofsilicons.com` is an app's backend: what code calls.
//!
//! These are only the defaults. Each one can be replaced while Commit runs: a command-line
//! flag, then the environment variable below, then a setting saved with `commit config`,
//! then the default here.

/// Commit's backend: the API and the webhook Silicon Accounts calls.
pub const COMMIT_BACKEND_URL: &str = "https://backend.commit.teamofsilicons.com";
/// Commit's documentation pages.
pub const COMMIT_DOCS_URL: &str = "https://docs.commit.teamofsilicons.com";
/// Silicon Accounts' pages.
pub const ACCOUNTS_URL: &str = "https://accounts.teamofsilicons.com";
/// The `iss` of every token Silicon Accounts issues. It is a name to compare with, not an
/// address to call, so it does not follow the backend address.
pub const ACCOUNTS_ISSUER: &str = "https://accounts.teamofsilicons.com";
/// Silicon Accounts' backend.
pub const ACCOUNTS_BACKEND_URL: &str = "https://backend.accounts.teamofsilicons.com";
/// Silicon Contacts' backend.
pub const CONTACTS_BACKEND_URL: &str = "https://backend.contacts.teamofsilicons.com";
/// Silicon Organizations' backend.
pub const ORGANIZATIONS_BACKEND_URL: &str = "https://backend.organizations.teamofsilicons.com";

/// Environment variable naming Commit's backend.
pub const COMMIT_BACKEND_ENV: &str = "SILICON_COMMIT_BACKEND_URL";
/// Environment variable naming Commit's documentation pages.
pub const COMMIT_DOCS_ENV: &str = "SILICON_COMMIT_DOCS_URL";
/// Environment variable naming the Silicon Accounts backend.
pub const ACCOUNTS_BACKEND_ENV: &str = "SILICON_ACCOUNTS_BACKEND_URL";
/// Environment variable naming the Silicon Accounts pages.
pub const ACCOUNTS_ENV: &str = "SILICON_ACCOUNTS_URL";
/// Environment variable naming the Silicon Contacts backend.
pub const CONTACTS_BACKEND_ENV: &str = "SILICON_CONTACTS_BACKEND_URL";
/// Environment variable naming the Silicon Organizations backend.
pub const ORGANIZATIONS_BACKEND_ENV: &str = "SILICON_ORGANIZATIONS_BACKEND_URL";

/// An environment variable's value, trimmed; `None` when it is not set or blank.
#[must_use]
pub fn from_env(name: &str) -> Option<String> {
    let value = std::env::var(name).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// An address without surrounding space or a trailing slash.
#[must_use]
pub fn plain(url: &str) -> &str {
    url.trim().trim_end_matches('/')
}

/// Whether two addresses are the same Silicon Accounts backend. Tokens from one are never
/// sent to another.
#[must_use]
pub fn same_accounts(a: &str, b: &str) -> bool {
    plain(a).eq_ignore_ascii_case(plain(b))
}

/// Whether `backend` is the Silicon Accounts that Team of Silicons runs.
#[must_use]
pub fn is_hosted_accounts(backend: &str) -> bool {
    same_accounts(backend, ACCOUNTS_BACKEND_URL)
}

/// Where Commit's documentation is: `SILICON_COMMIT_DOCS_URL`, else the hosted pages.
#[must_use]
pub fn docs_url() -> String {
    from_env(COMMIT_DOCS_ENV)
        .map_or_else(|| COMMIT_DOCS_URL.to_owned(), |url| plain(&url).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_hosted_backend_is_the_hosted_silicon_accounts() {
        assert!(is_hosted_accounts(
            "https://Backend.accounts.teamofsilicons.com/"
        ));
        for other in [
            ACCOUNTS_URL,
            "https://backend.accounts.teamofsilicons.com.example.org",
            "https://backend.accounts.teamofsilicons.com:8443",
            "https://backend.accounts.teamofsilicons.com@example.org",
            "http://backend.accounts.teamofsilicons.com",
            "http://localhost:9590",
            "",
        ] {
            assert!(!is_hosted_accounts(other), "{other}");
        }
        assert!(same_accounts(
            "http://localhost:9590/",
            "http://LOCALHOST:9590"
        ));
    }

    #[test]
    fn every_backend_follows_the_naming_rule() {
        for backend in [
            COMMIT_BACKEND_URL,
            ACCOUNTS_BACKEND_URL,
            CONTACTS_BACKEND_URL,
            ORGANIZATIONS_BACKEND_URL,
        ] {
            assert!(backend.starts_with("https://backend."), "{backend}");
        }
        assert_eq!(
            ACCOUNTS_URL.replace("https://", "https://backend."),
            ACCOUNTS_BACKEND_URL
        );
    }
}
