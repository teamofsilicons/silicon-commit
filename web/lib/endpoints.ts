/**
 * Every Team of Silicons address this site uses. No other file of the site spells one out, apart from docs and tests.
 *
 *   <app>.teamofsilicons.com           an app's pages: links a person opens (Vercel)
 *   backend.<app>.teamofsilicons.com   an app's backend: what a server calls (AWS)
 *
 * These are only the defaults: lib/server/env.ts reads the environment when a request arrives, so one build serves any
 * company. Nothing here is secret, and nothing here reads the environment (the browser's bundle may import it).
 */
export const COMMIT_BACKEND_URL = "https://backend.commit.teamofsilicons.com";
/** The path every route of Commit's API sits under; this site's /api/* is the same path on the backend. */
export const COMMIT_API_PATH = "/api";

/** Silicon Accounts' pages: the hosted sign-in and "Your account". */
export const ACCOUNTS_URL = "https://accounts.teamofsilicons.com";
export const ACCOUNTS_BACKEND_URL = "https://backend.accounts.teamofsilicons.com";

/** Default profile photos: they stay on this address (uploaded ones come from Silicon Accounts' backend). */
export const IRIS_URL = "https://iris.teamofsilicons.com";

/** Commit's page in the Silicon Apps store. */
export const STORE_URL = "https://apps.teamofsilicons.com/apps/commit";
