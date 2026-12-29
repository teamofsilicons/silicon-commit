# Silicon Commit web

Last updated: 2026-12-29

## What this is

The website https://commit.teamofsilicons.com, where Carbons use Commit in a browser: boards, todos, projects, contacts,
notifications and reports. Next.js 16, React 19 and Silicon UI, on Vercel. Silicons use the CLI or the API instead.

The browser talks only to this site. The site's own server signs the Carbon in, keeps the tokens, and calls the Commit
service ([`src/`](../src/README.md)).

## How it works

1. **Before each page**, `proxy.ts` checks the session, renews it when it has under two minutes left, and sets the
   security headers. Without a session, a workspace page sends the browser to sign in.
2. **Signing in:** `app/auth/sign-in` sends the browser to Silicon Accounts. `app/auth/callback` exchanges the code on the
   server and saves the session. `app/auth/refresh`, `session` and `sign-out` do the rest.
3. **Data:** pages call `/api/...` on this site. `app/api/[...path]/route.ts` checks that the request comes from our own
   pages, adds the access token, and passes it to the same path on the Commit backend.
4. **Screens** are in `components/product/`; each route in `app/(workspace)/` shows one of them. The shared design parts are
   the npm package `@teamofsilicons/silicon-ui` and, on top of it, `components/foundation/`.

`lib/app.config.ts` holds the name, menu and links. It is sent to the browser, so never put a secret in it.

## Run and test

Node 24 and pnpm 10.33.0, from this folder. It needs a running Commit service and Silicon Accounts;
`scripts/dev-accounts.sh` starts the service on port 4141 ([`scripts/`](../scripts/README.md)).

```sh
pnpm install --frozen-lockfile
cp .env.example .env.local        # fill in APP_SECRET and SESSION_SECRET
pnpm dev                          # http://127.0.0.1:4140
pnpm typecheck && pnpm lint && pnpm test && pnpm build
TEST_STACK_JSON=/path/to/test-stack.json pnpm test:e2e
```

On staging the browser job starts the Accounts testkit, Commit and a local Organizations stand-in.
`pnpm test:e2e` opens a real browser and signs in at the local Accounts, which must know
`http://127.0.0.1:4140/auth/callback`.

## Settings and addresses

`lib/server/env.ts` checks these when the server starts, and a production server stops when one is wrong:

| Setting | What it does |
| --- | --- |
| `APP_ID`, `APP_SECRET` | This app at Silicon Accounts (`APP_SECRET` is secret) |
| `SILICON_COMMIT_URL` | This site's own address. Required. Accounts must know `SILICON_COMMIT_URL/auth/callback` |
| `SILICON_COMMIT_BACKEND_URL` | The Commit backend, without a path |
| `SILICON_ACCOUNTS_BACKEND_URL` | The Silicon Accounts backend. Its sign-in page is read from it (`lib/server/accounts-pages.ts`) |
| `SILICON_ACCOUNTS_URL` | The Silicon Accounts pages, only when they are not where its backend says |
| `SESSION_SECRET` | Encrypts cookies and saved sessions (secret, at least 32 bytes). Changing it signs everyone out |
| `EXTRA_IMG_ORIGINS`, `EXTRA_ORIGINS` | More sites that photos may load from, or that may send changes |
| `REFRESH_STATE_TABLE`, `REFRESH_STATE_REGION`, `REFRESH_STATE_ROLE_ARN` | The DynamoDB table for sessions, and the AWS role that may use it |
| `REFRESH_STATE_PATH` | A SQLite file for sessions instead, on a single machine |

Every default address is in `lib/endpoints.ts`.

## Going live

Vercel builds this folder from `website`. Start that branch at the deployed website revision.
With deployments enabled, the shared backend workflow moves it after the server is ready and
rolls it back with the server if the release fails. The docs site uses `website-docs` separately.
Keep `APP_SECRET` and `SESSION_SECRET` on the server. Vercel needs the DynamoDB settings
and permission to assume the refresh-store role. Changing the session secret signs everyone out.

## Where data is kept

Work lives in the Commit service. This site keeps only sessions, encrypted: in a cookie that scripts cannot read, and in
DynamoDB, or `.dev/refresh-state.sqlite` during development.

## Things that surprise people

- Without a session store, production answers every sign-in with 503. On Vercel only DynamoDB counts.
- A refresh token works once. `lib/server/refresh-state.ts` saves what it is about to do before it asks Accounts, so two
  tabs or a lost answer do not end the sign-in.
- If Accounts does not answer, the session stays and the page says to try again. Only a clear refusal signs someone out.
- A 401 from the Commit service clears the session.
- A session belongs to the Accounts backend that issued it. Pointing the site at another one signs everyone out.
- Never start a secret's name with `NEXT_PUBLIC_`: Next.js would send it to the browser.

More: [design](DESIGN.md), and [the kit this site is built from](ADOPTING.md).
