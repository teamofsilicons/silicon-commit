# The previous website (not used)

Last updated: 2026-12-26

## What this is

Commit's first website, in SolidJS with a small Node server. It is kept only to look things up. Work on the current one
in [`web/`](../web/README.md).

**It cannot sign in to today's service.** It uses the sign-in system from before Silicon Accounts: its server calls
`/api/v1/auth/login` and `/api/v1/auth/refresh`, which Commit no longer has. So going back to it means going back to an old service and
an old database too.

## How it worked

- `src/` is the browser app: `Todos.tsx`, `Projects.tsx`, `Notifications.tsx`, and `api.ts` for the calls.
- `server/gateway.ts` signed people in, kept their tokens in encrypted cookies and passed `/api/*` on to the service.
  `server/node.ts` ran it on a machine and `server/vercel.ts` on Vercel.
- It has no database. Everything it kept was in the browser.

## Run and test

With Node 24, against made-up data. It needs no other service:

```sh
cd frontend
npm ci
npm test
npm run fixture     # a stand-in service on port 4326
# in a second terminal:
COMMIT_API_ORIGIN=http://127.0.0.1:4326 IAM_AUTH_ORIGIN=http://127.0.0.1:4326 \
  FRONTEND_ORIGIN=http://127.0.0.1:4337 npm run dev -- --port 4337
```

## Settings and addresses

`.env.example` lists them: `COMMIT_API_ORIGIN` (the service), `IAM_AUTH_ORIGIN` (the old sign-in), `FRONTEND_ORIGIN` (this
site) and `SESSION_COOKIE_KEY` (encrypts the cookies, secret).

## Things that surprise people

- GitHub does not build or test this folder.
- Without `COMMIT_API_ORIGIN` it calls `backend.commit.teamofsilicons.com`, which answers 410 (retired).
- `verification.md`, `design-qa.md` and `UIARC.md` are records from when it was built.
