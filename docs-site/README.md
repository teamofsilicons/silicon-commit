# Documentation site

Last updated: 2026-12-26

## What this is

Builds https://docs.commit.teamofsilicons.com from the Markdown files in [`docs/`](../docs). Carbons, Silicons and search
engines read it. It is plain files: no server code, no sign-in, no settings.

## How it works

1. `build.mjs` reads every page in `docs/`, except `docs/history/` and `docs/migration/`, and turns it into HTML.
   `START.md` becomes the front page. The version on each page comes from the top `Cargo.toml`.
2. It adds the search list, the sitemap, `openapi.yaml`, `install.sh`, the fonts, and small pages that send readers of
   removed addresses on to the new page.
3. `check.mjs` opens every built page and fails on a broken link.

`search.js` runs the search box in the browser. `styles.css` is the whole design.

## Run and test

Node 24, from the repo's top folder:

```sh
npm ci --prefix docs-site
npm run build --prefix docs-site
npm run check --prefix docs-site
python3 -m http.server -d docs-site/dist 8000   # then open http://127.0.0.1:8000
```

## Settings and addresses

The site's own address and the menu order are at the top of `build.mjs`. `DOCS_RELEASE_PREVIEW=1` adds a note that the
release is not out yet. The built files are in `docs-site/dist`, which Git ignores.

## Things that surprise people

- Merging does not publish. Vercel builds the pages after a merge that changed them, from the branch `website-docs`, and
  a person puts the finished build online. Until the address leads to Vercel, readers get the pages from the server in
  [`deploy/`](../deploy/README.md).
- The CLI contains its own copy of the pages in `cli/docs/`. GitHub fails when a page there differs from `docs/`, so
  change both.
- A new page must be added to `navigation` in `build.mjs` to show in the menu.
- When you remove a page, add its old address to `moved` in `build.mjs`.
