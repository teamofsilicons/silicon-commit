/** The boot check: every setting read at once, one exact sentence per problem, never a secret's value. */
import assert from "node:assert/strict";
import { test } from "node:test";
import { allowedOrigins, callbackUrl, EnvError, readEnv, secureCookies } from "../lib/server/env";
import { TEST_ENV } from "./env";

const read = (overrides: Record<string, string | undefined>) => {
  const source: Record<string, string | undefined> = { ...TEST_ENV, ...overrides };
  for (const [key, value] of Object.entries(overrides)) if (value === undefined) delete source[key];
  return readEnv(source);
};

const problemsOf = (overrides: Record<string, string | undefined>): string[] => {
  try {
    read(overrides);
  } catch (error) {
    assert.ok(error instanceof EnvError, `expected an EnvError, got ${error}`);
    return error.problems;
  }
  assert.fail("expected the environment to be refused");
};

test("a complete environment is read and normalised", () => {
  const env = read({ SILICON_ACCOUNTS_URL: "http://localhost:9590/", SILICON_COMMIT_BACKEND_URL: "http://127.0.0.1:4261/" });
  assert.equal(env.appId, "webkit");
  assert.equal(env.accountsUrl, "http://localhost:9590");
  assert.equal(env.accountsApiUrl, "http://127.0.0.1:9589");
  assert.equal(env.appApiUrl, "http://127.0.0.1:4261/api");
  assert.equal(env.publicUrl, "http://127.0.0.1:4260");
  assert.equal(callbackUrl(env), "http://127.0.0.1:4260/auth/callback");
  assert.equal(secureCookies(env), false);
});

test("APP_ID defaults to lib/app.config.ts", () => {
  assert.equal(read({ APP_ID: undefined }).appId, "commit");
});

test("every missing setting is named at once, with what to set", () => {
  const problems = problemsOf({ APP_SECRET: undefined, SESSION_SECRET: undefined, SILICON_COMMIT_URL: undefined });
  assert.equal(problems.length, 3);
  assert.match(problems[0]!, /^APP_SECRET is not set\. It is the app secret of "webkit" \(sa_app_…\)/);
  assert.match(problems[1]!, /^SESSION_SECRET is not set\. .*openssl rand -base64 48$/);
  assert.match(problems[2]!, /^SILICON_COMMIT_URL is not set\. .*\{SILICON_COMMIT_URL\}\/auth\/callback\.$/);
  const error = (() => { try { read({ SILICON_COMMIT_URL: undefined }); } catch (failure) { return failure as EnvError; } })()!;
  assert.match(error.message, /^Commit cannot start: one setting is missing or wrong\.\n {2}- SILICON_COMMIT_URL is not set\./);
});

test("malformed values are refused with the reason, and secrets are never echoed", () => {
  const secret = "not-a-secret-value-123";
  const problems = problemsOf({ APP_SECRET: secret, SESSION_SECRET: "too short", APP_ID: "Web Kit!" });
  assert.ok(problems.some(problem => problem.startsWith('APP_ID is "Web Kit!"; an app_id is 2 to 40 characters')));
  assert.ok(problems.includes('APP_SECRET does not look like a Silicon Accounts app secret: those start with "sa_app_". Copy the secret of "Web Kit!" exactly.'));
  assert.ok(problems.includes("SESSION_SECRET is 9 bytes; it must be at least 32. Generate one with: openssl rand -base64 48"));
  assert.ok(!problems.join(" ").includes(secret), "the secret's value never appears");
  assert.ok(!problems.join(" ").includes("too short"), "the session secret's value never appears");
});

test("URLs must be http(s) origins where an origin is meant", () => {
  assert.deepEqual(problemsOf({ SILICON_ACCOUNTS_URL: "accounts.teamofsilicons.com" }), ['SILICON_ACCOUNTS_URL is "accounts.teamofsilicons.com", which is not a URL. Set it to something like https://accounts.teamofsilicons.com.']);
  assert.deepEqual(problemsOf({ SILICON_COMMIT_URL: "https://example.test/app" }), ['SILICON_COMMIT_URL is "https://example.test/app"; it must be an origin alone (scheme://host[:port]) without the path "/app", like https://commit.example.com.']);
  assert.deepEqual(problemsOf({ SILICON_ACCOUNTS_URL: "ftp://accounts.example" }), ['SILICON_ACCOUNTS_URL is "ftp://accounts.example"; it must start with https:// (or http:// for a local stack), like https://accounts.teamofsilicons.com.']);
  assert.deepEqual(problemsOf({ SILICON_COMMIT_BACKEND_URL: "https://user:pw@api.example" }), ['SILICON_COMMIT_BACKEND_URL is "https://user:pw@api.example"; it must not carry credentials, a query or a #fragment. Set it to something like https://backend.commit.teamofsilicons.com.']);
  assert.deepEqual(problemsOf({ EXTRA_IMG_ORIGINS: "http://127.0.0.1:9594, nope" }), ['EXTRA_IMG_ORIGINS has "nope", which is not an origin; each entry must look like https://example.com.']);
});

test("production needs https outside loopback", () => {
  assert.deepEqual(problemsOf({ NODE_ENV: "production", SILICON_COMMIT_URL: "http://remind.example" }), ['SILICON_COMMIT_URL is "http://remind.example"; in production it must use https:// (plain http is only for localhost and 127.0.0.1).']);
  const env = read({ NODE_ENV: "production", SILICON_COMMIT_URL: "https://remind.teamofsilicons.com", SILICON_ACCOUNTS_URL: undefined, SILICON_ACCOUNTS_BACKEND_URL: undefined });
  assert.equal(secureCookies(env), true);
  assert.equal(env.production, true);
  // A local production run (next start on a loopback address) is fine.
  assert.equal(read({ NODE_ENV: "production" }).publicUrl, "http://127.0.0.1:4260");
});

test("the same-origin guard accepts this site, EXTRA_ORIGINS and, in development, its loopback twin", () => {
  const dev = allowedOrigins(read({ EXTRA_ORIGINS: "https://webkit.example" }));
  assert.ok(dev.has("http://127.0.0.1:4260"));
  assert.ok(dev.has("http://localhost:4260"));
  assert.ok(dev.has("https://webkit.example"));
  assert.ok(!dev.has("http://localhost:4261"));
  const production = allowedOrigins(read({ NODE_ENV: "production", SILICON_COMMIT_URL: "https://webkit.example" }));
  assert.deepEqual([...production], ["https://webkit.example"]);
});

const PAGES = "https://accounts.teamofsilicons.com";
const BACKEND = "https://backend.accounts.teamofsilicons.com";
const OWN = "https://backend.accounts.example.org";
const NONE = { SILICON_ACCOUNTS_URL: undefined, SILICON_ACCOUNTS_BACKEND_URL: undefined, SILICON_COMMIT_BACKEND_URL: undefined };
/** [the backend this server calls, the pages (null: its backend has to say)] */
const accounts = (overrides: Record<string, string | undefined>) => {
  const env = read({ ...NONE, ...overrides });
  return [env.accountsApiUrl, env.accountsUrl];
};

test("with no address set, the site uses the hosted backends", () => {
  assert.deepEqual(accounts({}), [BACKEND, PAGES]);
  assert.equal(read(NONE).appApiUrl, "https://backend.commit.teamofsilicons.com/api");
});

test("SILICON_ACCOUNTS_BACKEND_URL is enough for another Silicon Accounts", () => {
  assert.deepEqual(accounts({ SILICON_ACCOUNTS_BACKEND_URL: `${OWN}/` }), [OWN, null]);
  assert.deepEqual(accounts({ SILICON_ACCOUNTS_BACKEND_URL: BACKEND }), [BACKEND, PAGES]);
  assert.deepEqual(accounts({ SILICON_ACCOUNTS_BACKEND_URL: OWN, SILICON_ACCOUNTS_URL: "https://accounts.example.org" }), [OWN, "https://accounts.example.org"]);
  assert.deepEqual(problemsOf({ SILICON_ACCOUNTS_BACKEND_URL: "http://accounts.example.org", NODE_ENV: "production", SILICON_COMMIT_URL: "https://commit.example.org" }), ['SILICON_ACCOUNTS_BACKEND_URL is "http://accounts.example.org"; in production it must use https:// (plain http is only for localhost and 127.0.0.1).']);
});

test("the names from before the address change are not read", () => {
  const before = { ACCOUNTS_URL: OWN, ACCOUNTS_API_URL: OWN, APP_API_URL: "https://api.example.org/api" };
  assert.deepEqual(accounts(before), [BACKEND, PAGES]);
  assert.equal(read({ ...NONE, ...before }).appApiUrl, "https://backend.commit.teamofsilicons.com/api");
  assert.equal(problemsOf({ SILICON_COMMIT_URL: undefined, PUBLIC_URL: "https://commit.example.org" }).length, 1);
});
