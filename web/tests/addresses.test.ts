/**
 * The addresses in use: one file holds them all, another Silicon Accounts names its own pages, and a sign-in is never
 * used with a Silicon Accounts that did not issue it.
 */
import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, test } from "node:test";
import { NextRequest } from "next/server";
import { GET as signIn } from "../app/auth/sign-in/route";
import { accountsPages, forgetAccountsPages } from "../lib/server/accounts-pages";
import { sealSession, sessionFromCookie, type StoredSession } from "../lib/server/session";
import { exchangeCode } from "../lib/server/tokens";
import { applyTestEnv, json, mockFetch, tokenBody } from "./env";

const PAGES = "https://accounts.teamofsilicons.com";
const OWN = "https://backend.accounts.example.org";
const DOCUMENT = { issuer: "https://accounts.example.org", authorization_endpoint: "https://sign-in.example.org/authorize" };
const BACKEND = "https://backend.accounts.teamofsilicons.com";
const NONE = { SILICON_ACCOUNTS_URL: undefined, SILICON_ACCOUNTS_BACKEND_URL: undefined, SILICON_COMMIT_BACKEND_URL: undefined };
const session = (ab?: string): StoredSession => ({
  v: 1, ab: ab as string, at: "eyJ.a.b", rt: "sar_1", ae: Date.now() + 1_000_000, re: Date.now() + 2_000_000, scope: "profile",
  acct: { uuid: "nln", kind: "carbon", id: "c:ada", display_name: "Ada", pfp_url: null, custodian: null },
});

let restore: () => void = () => undefined;
beforeEach(() => forgetAccountsPages());
afterEach(() => {
  restore();
  restore = () => undefined;
});

test("no other file of the site spells an address out", () => {
  const files: string[] = [];
  const walk = (dir: string) => {
    for (const name of readdirSync(dir)) {
      const path = join(dir, name);
      if (statSync(path).isDirectory()) walk(path);
      else if (/\.tsx?$/.test(name)) files.push(path);
    }
  };
  for (const dir of ["app", "components", "lib"]) walk(dir);
  files.push("proxy.ts", "instrumentation.ts", "next.config.ts");
  // Comments are docs: only addresses in code count.
  const code = (text: string) => text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
  const offenders = files.filter(path => path !== join("lib", "endpoints.ts") && /https?:\/\/[a-z.-]*teamofsilicons\.com/.test(code(readFileSync(path, "utf8"))));
  assert.deepEqual(offenders, []);
});

test("the hosted sign-in needs no question; another Silicon Accounts is asked once", async () => {
  applyTestEnv(NONE);
  let mock = mockFetch(() => json(500, {}));
  restore = mock.restore;
  assert.deepEqual(await accountsPages(), { url: PAGES, authorizeUrl: `${PAGES}/authorize` });
  assert.equal(mock.calls.length, 0);
  mock.restore();

  applyTestEnv({ ...NONE, SILICON_ACCOUNTS_BACKEND_URL: OWN });
  mock = mockFetch(() => json(200, DOCUMENT));
  restore = mock.restore;
  const expected = { url: "https://sign-in.example.org", authorizeUrl: "https://sign-in.example.org/authorize" };
  assert.deepEqual(await Promise.all([accountsPages(), accountsPages()]), [expected, expected]);
  assert.deepEqual(await accountsPages(), expected);
  assert.deepEqual(mock.calls.map(call => call.url), [`${OWN}/.well-known/openid-configuration`]);

  const response = await signIn(new NextRequest("http://127.0.0.1:4260/auth/sign-in", { headers: { host: "127.0.0.1:4260" } }));
  assert.equal(response.status, 303);
  assert.match(response.headers.get("location")!, /^https:\/\/sign-in\.example\.org\/authorize\?app_id=webkit&/);
});

test("an unusable answer sends nobody anywhere, and is not asked for again at once", async () => {
  applyTestEnv({ ...NONE, SILICON_ACCOUNTS_BACKEND_URL: OWN });
  for (const [status, body] of [
    [503, {}],
    [200, {}],
    [200, { authorization_endpoint: "http://sign-in.example.org/authorize" }],
    [200, { authorization_endpoint: "https://sign-in.example.org/elsewhere" }],
    [200, { authorization_endpoint: "javascript:alert(1)//authorize" }],
  ] as const) {
    forgetAccountsPages();
    const mock = mockFetch(() => json(status, body));
    restore = mock.restore;
    await assert.rejects(accountsPages(), /did not say where its sign-in page is/);
    const response = await signIn(new NextRequest("http://127.0.0.1:4260/auth/sign-in", { headers: { host: "127.0.0.1:4260" } }));
    assert.equal(response.headers.get("location"), "http://127.0.0.1:4260/sign-in?error=accounts_unreachable");
    assert.equal(mock.calls.length, 1);
    mock.restore();
  }
});

test("a sign-in is only read back for the Silicon Accounts that issued it", () => {
  const readable = (env: Record<string, string | undefined>, ab?: string) => {
    applyTestEnv({ ...NONE, ...env });
    return sessionFromCookie(sealSession(session(ab))) !== null;
  };
  const own = { SILICON_ACCOUNTS_BACKEND_URL: OWN };
  assert.equal(readable({}, BACKEND), true);
  assert.equal(readable(own, OWN), true);
  assert.equal(readable(own, BACKEND), false);
  assert.equal(readable({}, OWN), false);
  // Sign-ins from before the address change name no Silicon Accounts: they start again.
  assert.equal(readable({}), false);
  assert.equal(readable({}, PAGES), false);
});

test("a new sign-in remembers its Silicon Accounts, and is exchanged at the backend", async () => {
  applyTestEnv({ ...NONE, SILICON_ACCOUNTS_BACKEND_URL: OWN });
  const mock = mockFetch(() => json(200, tokenBody(1)));
  restore = mock.restore;
  const result = await exchangeCode("code", "verifier", {});
  assert.ok(result.ok);
  assert.equal(result.session.ab, OWN);
  assert.deepEqual(mock.calls.map(call => call.url), [`${OWN}/v1/oauth/token`]);
});
