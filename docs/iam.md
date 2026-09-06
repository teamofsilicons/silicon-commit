# Commit and Silicon IAM

Commit does no authentication of its own. It is an **Application** of Silicon
IAM, and every identity decision is IAM's.

Commit talks to IAM exclusively through the official
[`silicon-iam-client`](https://crates.io/crates/silicon-iam-client) crate.

## Signing in

An Application never collects a Carbon's or Silicon's IAM credentials, and
Commit does not. The sequence is:

1. The caller completes IAM's own hosted login.
2. IAM returns a **short-lived token**.
3. The caller posts only that token to `POST /api/v1/auth/login`.
4. Commit exchanges it using its application secret, which never leaves the
   server, and returns an access token, a refresh token, and the actor.

`POST /auth/refresh` rotates a session; `POST /auth/logout` revokes one — a
refresh token ends the whole family, an access token only itself.

## Authorizing a request

Every authenticated request carries an IAM access token and an `X-Org-ID`.
Commit introspects the token against that organization and checks that the two
halves of IAM's answer agree with each other and with the plane Commit is
serving: audience, client, organization, principal, actor kind, membership,
authorization epoch, expiry, scopes, and testing environment. A mismatch is
rejected. There is no offline validation and no cached authorization.

## Why Commit keeps its own membership directory

Measured against IAM 1.2.1 on 2026-09-06, an **application** access token is
refused by every directory read, even when the application holds
`memberships.read`:

| Call | Application token | Native IAM token |
| --- | --- | --- |
| `GET /organizations/{org}/directory/self` | 403 | 200 |
| `GET /organizations/{org}/directory/members` | 403 | 200 |
| `GET /organizations/{org}/silicons/{id}` | 403 | 200 |

The introspection snapshot is complete for the actor *itself* and says nothing
about anybody else. So Commit cannot ask IAM "does this assignee exist?" —
which it must know, because every todo names an assignee.

Commit therefore maintains its own membership directory, written from the two
authenticated sources it does have:

1. **Introspection**, on every authenticated request, which records the acting
   principal.
2. **Signed IAM events** at `POST /webhook/`, which record everybody else's
   membership changes.

Assignment resolves against that directory and **fails closed**: a member
Commit has never observed cannot be assigned work. Commit does not infer that
somebody exists from an organization role, a handle suffix, or anything else.

The practical consequence: a colleague who has never used Commit may not be
assignable yet. They become assignable when they sign in once, or when IAM
delivers an event naming them.

This is a limitation of IAM as it stands, not a design choice, and lifting it
needs a change *in IAM*: either directory reads for application tokens holding
`memberships.read`, or a dedicated visibility lookup for one target Silicon.

## The event webhook

`POST /webhook/` at `backend.commit.teamofsilicons.com` receives IAM's signed
events: memberships created and removed, roles changed, sessions revoked.

Commit verifies the signature over the exact raw bytes **before** parsing
anything, deduplicates on the IAM event ID, and orders on the aggregate
version, so a replayed or out-of-order delivery can never revive a stale
membership. An authentic event that carries nothing Commit projects is
acknowledged and recorded as applied-to-nothing.

An event wrapped for a testing environment carries a `test.testing_key`. Commit
compares it in constant time, routes to that environment, and never logs or
persists it.

## Testing environments

Commit's testing environments are paired with **IAM testing environments**.
Commit cannot run a testing environment against production IAM at all. See
[testing-environments.md](testing-environments.md).

## Configuration

| Variable | Meaning |
| --- | --- |
| `COMMIT_IAM_BASE_URL` | IAM service root. The client owns every path below it. |
| `COMMIT_IAM_APP_ID` | Commit's canonical application ID, `{org_id}>{handle}`. |
| `COMMIT_IAM_APP_SECRET` | Commit's application secret. Server-side only. |
| `COMMIT_IAM_WEBHOOK_SECRET` | Signing secret for IAM's deliveries to `/webhook/`. |
| `COMMIT_IAM_WEBHOOK_KEY_VERSION` | Key version bound to that secret, for rotation. |
| `COMMIT_AUTH_MODE` | `iam` in production. `trusted_headers` is a development-only identity provider and is refused in production. |
