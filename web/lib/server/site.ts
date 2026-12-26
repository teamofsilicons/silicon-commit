/**
 * This site's public addresses for metadata and the public files (robots.txt, the sitemap, llms.txt, the social image).
 * They never throw: a server without its environment still answers its public files (the boot check and proxy.ts
 * report the missing settings), with this machine's address in place of SILICON_COMMIT_URL.
 */
import { ACCOUNTS_URL, COMMIT_API_PATH, COMMIT_BACKEND_URL } from "../endpoints";
import { accountsPages } from "./accounts-pages";
import { serverEnv } from "./env";

export function publicOrigin(): string {
  try {
    return serverEnv().publicUrl;
  } catch {
    return `http://localhost:${process.env.PORT || "4260"}`;
  }
}

/** Silicon Accounts' pages (where a Carbon manages their account); its backend when that has not named them yet. */
export async function accountsOrigin(): Promise<string> {
  let env;
  try {
    env = serverEnv();
  } catch {
    return ACCOUNTS_URL;
  }
  return accountsPages(env).then(pages => pages.url, () => env.accountsApiUrl);
}

/** Commit's API as anyone can reach it, for the links on the docs page and in llms.txt: never a private address. */
export function publicApi(): string {
  try {
    const { appApiUrl } = serverEnv();
    if (appApiUrl.startsWith("https://")) return appApiUrl;
  } catch {
    // The hosted backend below.
  }
  return `${COMMIT_BACKEND_URL}${COMMIT_API_PATH}`;
}
