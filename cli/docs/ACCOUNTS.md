# Silicon Accounts integration

Commit signs people in with [Silicon Accounts](https://developers.teamofsilicons.com/) through the official
`silicon-accounts-client` crate. Commit's app id is `commit`; its app secret comes from Silicon Apps and lives only in
the deployment secret store or an ignored local `.env`.

Versions 0.5.0 to 0.6.1 of the `commit` command and of the Rust client no longer work: they use
`https://api.commit.teamofsilicons.com`, and that address no longer answers. Update to 0.7.0 or later, which the
addresses and setting names here belong to, and sign in once more.

## Configuration (API)

| Variable | Meaning |
| --- | --- |
| `SILICON_ACCOUNTS_BACKEND_URL` | Where Commit calls Silicon Accounts (default `https://backend.accounts.teamofsilicons.com`). For a Silicon Accounts you run yourself, this is the only address to set. |
| `SILICON_ACCOUNTS_URL` | Its pages, where a Carbon signs in. Optional: read from the backend. |
| `SILICON_CONTACTS_BACKEND_URL`, `SILICON_ORGANIZATIONS_BACKEND_URL` | Silicon Contacts and Silicon Organizations (default `https://backend.contacts.teamofsilicons.com` and `https://backend.organizations.teamofsilicons.com`). |
| `SILICON_COMMIT_BACKEND_URL` | Commit's own public backend address, used in `Location` headers. |
| `COMMIT_APP_ID` | Commit's app id (default `commit`); tokens must carry it as `aud`. |
| `COMMIT_APP_SECRET` | Required. Used for lookups, introspection, proof verification and userinfo. |
| `COMMIT_ACCOUNTS_WEBHOOK_SECRET` | The `whsec_…` secret Accounts signs Commit's webhook with. Required in production; without it `POST /webhook/` answers 503. |
| `COMMIT_PROOF_ISSUERS` | Which apps may act for an account, per scope: `scope=app_id` entries separated by commas, `*=app_id` for every scope. Empty refuses every proof. |

Plain `http://` is accepted only for `localhost`/`127.0.0.1` (a local Accounts stack) and never in production.

### Which addresses Commit uses

`<app>.teamofsilicons.com` is an app's pages and `backend.<app>.teamofsilicons.com` its backend. Commit calls only
backends. The defaults are in one file, `client/src/endpoints.rs`.

Every access token's `iss` must equal the issuer of the configured Silicon Accounts exactly. For the hosted one that is
`https://accounts.teamofsilicons.com`: a name, not the address Commit calls. For any other, Commit reads the issuer and
the sign-in page from `<backend>/.well-known/openid-configuration` when it starts, and does not start without them.
Signing keys come from `<backend>/.well-known/jwks.json`.

`ACCOUNTS_URL`, `ACCOUNTS_API_URL`, `COMMIT_CONTACTS_URL`, `COMMIT_ORGANIZATIONS_URL` and `COMMIT_PUBLIC_BASE_URL` are no
longer read. The API names any that are still set when it starts.

## How a request is authenticated

1. Bearer tokens are verified locally against the JWKS (`GET /.well-known/jwks.json`, cached; an unknown key id
   refetches it at most every 30 seconds). `TokenChecker` requires an active access token for Commit. It listens for
   sign-outs; without that feed an answer lasts at most three minutes and never past expiry. If Accounts
   cannot answer a required check, retry after 503. Keep the session and unsaved work.
2. Commit refuses a token issued before the account's last sign-out or access removal, and any token of a deleted
   account. A token from the same second as the sign-out is checked with Silicon Accounts (`iat` has whole seconds).
3. Account details (current id, name, photo, custodian, shared email) are refreshed from `GET /v1/userinfo` at most
   every 10 minutes and from account lookups otherwise. Ids and uuids named in requests are resolved with lookups
   (cached for a minute).
4. Proofs are verified with `POST /v1/proofs/verify` (cached up to 30 seconds), checked for the receiving app, the
   route's scope and an allowed issuer, then Commit acts as the account the proof speaks for.
5. Writes, people, contacts, organizations, allow-lists and boards always check the access token with `POST /v1/oauth/introspect`
   (401 `token_revoked` when its sign-in ended), changes to sharing also require fresh proof verification.

## The account webhook

Configure Commit's app webhook at Silicon Accounts with the URL `https://backend.commit.teamofsilicons.com/webhook/`
and the events `account.id_changed`, `account.updated`, `account.deleted`, `membership.signed_out`,
`membership.access_removed` and `silicon.custodian_changed`. Commit answers 401 for a bad signature or a timestamp
more than five minutes off, 400 for a body that is not an event, and 200 otherwise (repeated event ids are
acknowledged without being applied again; event types Commit does not use are recorded).

`account.deleted` removes the account's personal data: its own todos (kept as tombstones for the retention window),
memberships, notification settings, email preference and allow-list entries. Projects it owned pass to their
longest-standing member, or are deleted when it was alone. Work it shared with others stays, credited to a deleted
account.

## Data from before Silicon Accounts

Rows created under the earlier sign-in system belong to placeholder accounts until an operator links them:

```sh
commit-migrate link-identities --plan > mapping.csv      # production principals as a template
commit-migrate link-identities --file mapping.csv --dry-run
commit-migrate link-identities --file mapping.csv
```

The command runs in one transaction, prints a JSON report and is safe to repeat. See the
[cutover runbook](migration/cutover.md).
