/**
 * The Silicon Accounts pages this site sends people to. For the hosted Silicon Accounts, or when SILICON_ACCOUNTS_URL is
 * set, they are known. For any other, its backend says where they are (`/.well-known/openid-configuration`), so whoever
 * runs one only has to set SILICON_ACCOUNTS_BACKEND_URL. The answer is kept for ten minutes, and used past that when the
 * backend does not answer.
 */
import { serverEnv, type ServerEnv } from "./env";

export interface AccountsPages {
  /** The site a Carbon manages their account on (no trailing slash). */
  url: string;
  /** The hosted sign-in page. */
  authorizeUrl: string;
}

const KEEP_MS = 10 * 60_000;
/** After a failure, wait this long before asking again, so pages do not each wait for a backend that is down. */
const RETRY_MS = 10_000;
const found = new Map<string, { pages: AccountsPages; at: number }>();
const failed = new Map<string, { reason: string; at: number }>();
const running = new Map<string, Promise<AccountsPages>>();

async function discover(backend: string): Promise<AccountsPages> {
  const response = await fetch(`${backend}/.well-known/openid-configuration`, {
    headers: { Accept: "application/json" },
    cache: "no-store",
    redirect: "error",
    signal: AbortSignal.timeout(5_000),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const body = (await response.json()) as { authorization_endpoint?: unknown };
  if (typeof body.authorization_endpoint !== "string") throw new Error("it names no authorization_endpoint");
  const page = new URL(body.authorization_endpoint);
  // An https backend never sends a person to plain http, and never to anything but a page.
  if (page.protocol !== "https:" && !(page.protocol === "http:" && backend.startsWith("http:"))) throw new Error("its sign-in page must use https");
  if (page.username || page.password || page.search || page.hash || !page.pathname.endsWith("/authorize")) throw new Error("its authorization_endpoint is not a plain /authorize address");
  const authorizeUrl = `${page.origin}${page.pathname}`;
  return { url: authorizeUrl.slice(0, -"/authorize".length), authorizeUrl };
}

/** Throws when another Silicon Accounts has not said yet where its pages are. */
export async function accountsPages(env: ServerEnv = serverEnv()): Promise<AccountsPages> {
  if (env.accountsUrl) return { url: env.accountsUrl, authorizeUrl: `${env.accountsUrl}/authorize` };
  const backend = env.accountsApiUrl;
  const known = found.get(backend);
  if (known && Date.now() - known.at < KEEP_MS) return known.pages;
  const failure = failed.get(backend);
  if (failure && Date.now() - failure.at < RETRY_MS) {
    if (known) return known.pages;
    throw new Error(failure.reason);
  }
  let run = running.get(backend);
  if (!run) {
    run = discover(backend).finally(() => running.delete(backend));
    running.set(backend, run);
  }
  try {
    const pages = await run;
    found.set(backend, { pages, at: Date.now() });
    failed.delete(backend);
    return pages;
  } catch (error) {
    const reason = `Silicon Accounts at ${backend} did not say where its sign-in page is: ${error instanceof Error ? error.message : String(error)}.`;
    failed.set(backend, { reason, at: Date.now() });
    if (known) return known.pages;
    throw new Error(reason);
  }
}

/** For the unit tests. */
export function forgetAccountsPages(): void {
  found.clear();
  failed.clear();
  running.clear();
}
