/** The public files built from lib/app.config.ts: robots.txt, the sitemap and the llms.txt stub. */
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { llmsTxt, robotsTxt, sitemapXml } from "../lib/agent/files";
import { appConfig } from "../lib/app.config";
import { LOGO_MARK } from "../lib/app-logo";
import { markSvg } from "../lib/brand-svg";

const ORIGIN = "https://webkit.example";

test("robots.txt opens the public pages and keeps the workspace, sign-in and the proxy out", () => {
  const text = robotsTxt(ORIGIN);
  assert.ok(text.startsWith(`# ${ORIGIN}: ${appConfig.name}.`));
  for (const line of ["User-agent: ClaudeBot", "User-agent: *", "Allow: /", "Allow: /llms.txt", "Disallow: /api/", "Disallow: /auth/", "Disallow: /sign-in", ...appConfig.nav.map(item=>`Disallow: ${item.href}`), `Sitemap: ${ORIGIN}/sitemap.xml`]) {
    assert.ok(text.split("\n").includes(line), line);
  }
});

test("the sitemap lists the public pages with their date", () => {
  const xml = sitemapXml(ORIGIN, "2026-10-10");
  assert.match(xml, /^<\?xml version="1\.0" encoding="UTF-8"\?>/);
  assert.ok(xml.includes(`<url><loc>${ORIGIN}/</loc><lastmod>2026-10-10</lastmod></url>`));
  assert.ok(xml.includes(`<loc>${ORIGIN}/llms.txt</loc>`));
});

test("llms.txt says what the app is, how a Silicon installs it and signs in, and where the docs are", () => {
  const text = llmsTxt(ORIGIN, "https://backend.commit.teamofsilicons.com/api");
  assert.ok(text.startsWith(`# ${appConfig.name}\n\n> ${appConfig.tagline}\n`));
  assert.ok(text.includes(`\`silicon-apps install ${appConfig.appId}\``));
  assert.ok(text.includes(`\`silicon-accounts login --app ${appConfig.appId} -q | ${appConfig.cli!.command} login --slt-stdin\``));
  assert.ok(text.includes(`- [Docs](${appConfig.links.docs})`));
  for (const word of ["AI agent", "human", "user account", "organization", " org ", "Honeycomb", "IAM"]) assert.ok(!text.includes(word), `never "${word}"`);
});

test("the logo is the mark in ink on a cream square, and the tab icon is the mark alone", () => {
  const svg = markSvg();
  assert.ok(svg.startsWith("<svg "));
  assert.ok(svg.includes('<rect width="200" height="200" fill="#EDE8E0"/>'));
  assert.ok(svg.includes("#181818"));
  const icon = readFileSync("app/icon.svg", "utf8");
  assert.ok(icon.includes(LOGO_MARK.body));
  assert.ok(!icon.includes("<rect width"));
  assert.ok(icon.includes("@media (prefers-color-scheme: dark)"));
});
