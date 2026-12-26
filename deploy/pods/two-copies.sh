#!/bin/bash
# Proves that Commit runs as two copies: starts a database, two API copies and two workers from the pod image, exactly as
# deploy/pod.yaml says, and checks them. Needs only Docker. See README.md.
#
#   deploy/pods/two-copies.sh                 builds the image first
#   IMAGE=commit:abc deploy/pods/two-copies.sh   takes this one
. "$(dirname "$0")/test/stack.sh"

check() { tools two_copies.py "$1"; }
ready() { wait_for "$1" docker exec commit-pods-tools python3 -c "import urllib.request as u; u.urlopen('http://commit-pods-$1:8080/readyz')"; }
stopped_well() { [ "$(docker inspect -f '{{.State.ExitCode}} {{.State.OOMKilled}}' "commit-pods-$1")" = "0 false" ]; }
rights() { sql -d "$1" -v api_role=commit_api -v worker_role=commit_worker <"$repo/tests/postgres_runtime_grants.sql" >/dev/null; }

start_surroundings

say "migrate: an empty database, and users without any rights"
migrate
rights commit
say "migrate again: nothing left to change, same rights"
sql -d commit -c 'REVOKE ALL ON commit.todos FROM commit_api'
migrate
rights commit
echo "   tables with row rules: $(sql -d commit -c 'SELECT count(*) FROM pg_class WHERE relrowsecurity')"

say "two API copies and two workers start, with a read-only disk and without the owner's address"
start api-1 serve; start api-2 serve; start worker-1 worker; start worker-2 worker
for name in api-1 api-2 worker-1 worker-2; do ready "$name"; done
check health
[ "$(docker exec commit-pods-db psql -X -A -t -U postgres -c "SELECT string_agg(DISTINCT usename, ' ' ORDER BY usename) FROM pg_stat_activity WHERE datname = 'commit'")" = "commit_api commit_worker" ]

say "1. what copy 1 saves, copy 2 reads at once; the same for sign-in"
check shared
say "   a message from Silicon Accounts at copy 1 also counts at copy 2"
check ended

say "2. live connections: left out, Commit has none"

say "3. timed work happens once: webhooks and emails with two workers"
check once
say "   one worker is stopped in the middle"
check slow_deliveries
docker stop commit-pods-worker-1 >/dev/null
stopped_well worker-1
check after_stop
say "   one worker is killed in the middle"
docker start commit-pods-worker-1 >/dev/null; ready worker-1
check slow_deliveries
docker kill commit-pods-worker-1 >/dev/null
check after_kill

say "4. copy 1 is stopped in the middle of requests"
check traffic &
traffic=$!
sleep 6
most=$(sql -c "SELECT max(n) FROM (SELECT count(*) n FROM pg_stat_activity WHERE usename = 'commit_api' GROUP BY client_addr) t")
before=$(date +%s)
docker stop commit-pods-api-1 >/dev/null
echo "   copy 1 needed $(($(date +%s) - before)) seconds to stop; database connections of one copy: $most"
wait "$traffic"
stopped_well api-1
[ "$most" -le 5 ]

say "logs: only JSON lines, no errors, no sign-ins"
for name in api-1 api-2 worker-1 worker-2; do docker logs "commit-pods-$name" 2>&1; done | docker exec -i commit-pods-tools python3 /test/logs.py

say "5. everything starts again with nothing kept"
docker rm -f commit-pods-api-1 commit-pods-api-2 commit-pods-worker-1 commit-pods-worker-2 >/dev/null
start api-1 serve; start api-2 serve; start worker-1 worker; start worker-2 worker
for name in api-1 api-2 worker-1 worker-2; do ready "$name"; done
check kept

say "a database copied without owners and rights: migrate gives both users what they need"
sql -c 'CREATE DATABASE commit_copy OWNER commit'
docker exec commit-pods-db sh -c 'pg_dump --no-owner --no-acl -U postgres commit | psql -X -q -v ON_ERROR_STOP=1 -U commit commit_copy' >/dev/null
export TEST_DATABASE=commit_copy
migrate
rights commit_copy
docker rm -f commit-pods-api-1 >/dev/null
start api-1 serve; ready api-1
check restored
