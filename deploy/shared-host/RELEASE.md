# Release Commit's backend on the shared machine

Last updated: 2026-12-26

**These steps have not been run yet.** They were put together from the files in this repo. First answer the questions at
[the end](#to-confirm-on-the-machine-before-the-first-release), and correct this page after each release.

**A release needs the CTO's yes.** Merging to `main` puts nothing live.

This covers the API, the worker, the database and the documentation site, not the [CLI](../../docs/RELEASES.md) or the
[website](../../web/README.md). Other products run on the same machine: touch only Commit's files and its two services.
Words in CAPITALS are for you to fill in.

## 1. Choose the commit

- `OLD` is the commit that runs now: `commit` in `https://backend.commit.teamofsilicons.com/api/v1/version`. Write it down.
  Only for the release that changes the addresses it is still on `api.commit.teamofsilicons.com`.
- `NEW` is a commit on `main` for which every job of the `ci` workflow passed. Cancelled is not passed: a new merge
  stops the run of the one before. The workflow in step 2 runs no tests.

```sh
gh run list --workflow ci.yml --commit NEW      # the full commit id
git diff --stat OLD NEW -- migrations deploy/postgres_runtime_grants.sql deploy/shared-host .env.example src/config.rs
```

The second command shows what else must change: the database (step 4), or the service files and settings (step 5).

## 2. Get the programs

The workflow **Build pinned ARM64 backend image** builds `commit-api`, `commit-worker` and `commit-migrate` for ARM64,
with the commit built in. Start it with a release branch (this also starts the CLI build, which publishes nothing), then
copy the programs out of the image on a computer with Docker:

```sh
git push origin NEW:refs/heads/release/VERSION
gh run list --workflow backend-image.yml        # shows RUN_ID
gh run download RUN_ID --name commit-arm64-backend-image --dir release
shasum -a 256 -c release/SHA256SUMS && cat release/SOURCE_REVISION     # must be NEW
docker load -i release/commit-arm64-image.tar.gz
docker create --name commit-release silicon-commit:candidate
for p in commit-api commit-worker commit-migrate; do docker cp commit-release:/usr/local/bin/$p .; done
docker rm commit-release
```

For x86-64 there is no such workflow. Build this folder's [`Dockerfile`](Dockerfile) from a clean checkout of `NEW` with
`--file deploy/shared-host/Dockerfile --platform linux/amd64 --build-arg GIT_COMMIT_SHA=NEW`; without that argument the version says `unknown`.

## 3. Back up the database

Do this before you change anything. If there are new migrations (step 4), first stop both services, so that nothing is
written after the backup: `systemctl stop commit-api commit-worker`. The downtime then starts here.

Make the backup and wait until it is complete. Before a release with migrations, also restore it into a separate
database and look at the data. If the database is still on Amazon RDS, step 7 and "Rollback" in the
[move notes](../../docs/migration/cutover.md) show the commands written for it.

## 4. Change the database, only if needed

There are new migrations when step 1 lists files in `migrations/`. If `OLD` is `unknown`, compare that folder with what
the database has run: `SELECT version, success FROM public._sqlx_migrations ORDER BY version;`

1. With both services stopped, run the new `commit-migrate` once, without arguments. It needs
   `COMMIT_ENVIRONMENT=production`, `COMMIT_MIGRATOR_DATABASE_URL` and `COMMIT_SCHEMA_OWNER`, and must sign in as the
   schema owner itself. If it fails, some migrations may already be in: leave the services stopped and see step 7.
2. Then, as a database administrator, give the API and the worker their access. Do this also when only the grants file
   changed. The second file checks the result and undoes its own test writes.

```sh
# Set PGHOST, PGDATABASE, PGUSER, PGPASSWORD, PGSSLMODE=verify-full and PGSSLROOTCERT first: no password in the command.
for f in deploy/postgres_runtime_grants.sql tests/postgres_runtime_grants.sql; do
  psql -X -v ON_ERROR_STOP=1 -v database_name=DATABASE -v schema_owner=OWNER \
    -v api_role=API_ROLE -v worker_role=WORKER_ROLE -f "$f" || break
done
```

## 5. Replace the programs

Make any change to the settings in `/etc/commit/` (keep a root-only copy of the old files) or to the service files (then
run `systemctl daemon-reload`). Put the new programs in `/opt/commit/bin/` as `commit-api.new` and `commit-worker.new`,
with the owner and mode of the old ones, and compare their `sha256sum` with your copies. As root:

```sh
cd /opt/commit/bin
ldd commit-api.new commit-worker.new      # stop if it says "not found"
cp -p commit-api commit-api.previous && cp -p commit-worker commit-worker.previous
mv commit-api.new commit-api && mv commit-worker.new commit-worker
systemctl restart commit-api commit-worker
```

**Downtime:** the API finishes open requests for up to 30 seconds, then the new one starts. Until then requests fail.
Webhooks and emails that are waiting stay in the database and go out afterwards.

## 6. Check

```sh
curl -fsS https://backend.commit.teamofsilicons.com/healthz           # {"status":"ok"}
curl -fsS https://backend.commit.teamofsilicons.com/readyz            # {"status":"ready"}: the database answers
curl -fsS https://backend.commit.teamofsilicons.com/api/v1/version    # "commit" is NEW
journalctl -u commit-worker --since "10 minutes ago"              # on the machine
```

The worker's log must say `Silicon Commit worker started`, and not `outbox poll failed` or, an hour later,
`retention cycle failed`. Then sign in at https://commit.teamofsilicons.com, open a todo and a project, and sign out.

## 7. Going back

**Without new migrations:** in `/opt/commit/bin`, copy the two `.previous` files to `.new` and `mv` them into place as
in step 5. Put back the old settings, restart and check: the version must show `OLD` again.

**With new migrations:** they cannot be undone. The only way back is the backup, which loses everything written since.
Once people have used the new version, prefer a corrected release. To restore: stop both services, restore the backup,
put its address in `COMMIT_DATABASE_URL` in both files in `/etc/commit/` if it is new, put the old programs back, start
and check. Never start old programs on the changed database unless someone has checked that they work with it.

## 8. The documentation site

Build it from a clean checkout of `NEW` with Node 24, and copy `commit-docs.tar.gz` to the machine:

```sh
npm ci --prefix docs-site && npm run build --prefix docs-site && npm run check --prefix docs-site
tar -czf commit-docs.tar.gz -C docs-site/dist .
```

On the machine, as root, in the folder with that file:

```sh
mkdir /opt/commit/docs-next && tar -xzf commit-docs.tar.gz -C /opt/commit/docs-next
chmod -R a+rX /opt/commit/docs-next
rm -rf /opt/commit/docs-previous
mv /opt/commit/docs /opt/commit/docs-previous && mv /opt/commit/docs-next /opt/commit/docs
```

Caddy reads this folder directly, so nothing restarts. Check the version on https://docs.commit.teamofsilicons.com.
To go back, swap the two folders again.

## To confirm on the machine before the first release

1. Is the processor ARM64 or x86-64 (`uname -m`)? The previous machine was ARM64.
2. Is its C library (`ldd --version`) new enough for programs built on Debian 12, as the `Dockerfile` does? How were the
   programs that run there now built?
3. How do you get a root shell, and who can? The machine was set up through AWS Systems Manager.
4. How do files get onto it? `deploy/aws/host.py` is set to the previous machine.
5. Where does the database run: still the RDS instance `silicon-commit-production`, or somewhere else? Is it called
   `silicon_commit`, `silicon_commit_accounts` or something else? Which computers can reach it, and do they have `psql`?
6. What are the schema owner, the API role and the worker role called? `postgres_runtime_grants.sql`, `aws/bootstrap.py`
   and `parallel/install.py` each use other names. Which administrator runs the grants, and can it act as both the API
   and the worker role? The file that checks the grants needs that.
7. Where are the passwords of the schema owner and that administrator kept?
8. How are backups made today, who can make one, and has one ever been restored?
9. Do the service files, the Caddyfile and `/opt/commit/bin/` on the machine match this folder's README and files? They
   were never read back.
10. Which commit does `/api/v1/version` report now?
