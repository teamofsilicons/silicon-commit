#!/bin/bash
# What Commit needs before it goes live, with the pod image:
#   1. every API call at least once: the normal case, without a sign-in, with somebody else's sign-in and with wrong
#      input. Also messages from Silicon Accounts and the worker's timed work
#   2. everything stops in the middle of work, and one copy starts again with nothing kept: nothing is lost or sent twice
#   3. a filled database of today's version, copied into a new one: `migrate` twice, then one copy runs on it
#   4. a crash in the middle of work: nothing is lost
# Needs only Docker. See README.md.
#
#   deploy/pods/every-call.sh IMAGE
. "$(dirname "$0")/test/stack.sh"

# One line for every table: how many rows, and a checksum of all of them.
contents() {
  sql -d "$1" <<'SQL'
SELECT format('%s.%s', schemaname, tablename), (xpath('//rows/text()', counted))[1], (xpath('//sum/text()', counted))[1]
  FROM pg_tables, query_to_xml(format(
         'SELECT count(*) AS rows, md5(string_agg(t::text, chr(10) ORDER BY t::text COLLATE "C")) AS sum FROM %I.%I AS t',
         schemaname, tablename), false, false, '') AS counted
 WHERE schemaname IN ('commit', 'commit_private', 'public') AND tablename <> '_sqlx_migrations' ORDER BY 1;
SQL
}
stop_everything() { # stops every copy at the same moment, the normal way; each has to end by itself and without an error
  local name running
  running=$(docker ps -a --format '{{.Names}}' | grep -E '^commit-pods-(api|worker)-') || return 0
  docker stop $running >/dev/null
  for name in $running; do
    [ "$(docker inspect -f '{{.State.ExitCode}} {{.State.OOMKilled}}' "$name")" = "0 false" ]
    docker rm "$name" >/dev/null
  done
}
waiting() { # how many webhooks and emails are not sent yet
  sql -d "$TEST_DATABASE" -c "SELECT (SELECT count(*) FROM commit.outbox_events WHERE delivered_at IS NULL AND dead_lettered_at IS NULL)
    + (SELECT count(*) FROM commit.email_jobs WHERE status = 'pending')"
}
interrupted() { # the copies ended in the middle of work: more is waiting than before it began
  local now; now=$(waiting)
  echo "   $((now - quiet)) webhooks and emails were still waiting"
  [ "$now" -gt "$quiet" ]
}
part() { # runs one part by itself: after a failure in it the next ones run all the same, so one run shows everything
  "$@" &
  wait "$!" || { echo "!! failed: $*"; failed=1; }
}

missing_right() { # the check of the rights must notice when the API may not run a function that its tables use
  say "the check of the rights finds a missing one"
  wait_for "a throwaway copy" sql -c 'CREATE DATABASE commit_check TEMPLATE commit'
  sql -d commit_check -c 'REVOKE EXECUTE ON FUNCTION commit_private.todo_status_array_is_unique(commit.todo_status[]) FROM commit_api'
  { rights commit_check 2>&1 || true; } | grep "commit_api writes .* may not run commit_private.todo_status_array_is_unique"
  sql -c 'DROP DATABASE commit_check'
}

failed=0
export TEST_DATABASE=commit
start_surroundings
migrate
rights commit
part missing_right
start api-1 serve; start api-2 serve; start worker-1 worker; start worker-2 worker
ready api-1 api-2 worker-1 worker-2

say "1. every call"
part tools every_call.py

timed_work() {
  say "timed work: webhooks that were delivered 40 days ago are deleted, newer ones stay"
  delivered() { sql -d commit -c "SELECT count(*) FROM commit.outbox_events WHERE status = 'delivered'"; }
  total=$(delivered)
  [ "$total" -gt 1 ]
  # Commit lets nobody change a delivered webhook, so the test has to leave out its triggers.
  sql -d commit <<'SQL'
SET session_replication_role = replica;
UPDATE commit.outbox_events
   SET created_at = created_at - interval '40 days', delivered_at = delivered_at - interval '40 days',
       purge_after = purge_after - interval '40 days'
 WHERE id = (SELECT id FROM commit.outbox_events WHERE status = 'delivered' ORDER BY id LIMIT 1);
SQL
  one_less() { [ "$(delivered)" = $((total - 1)) ]; }
  wait_for "the deletion" one_less
  sleep 5
  one_less
  echo "   $total before, $(delivered) after"
}
part timed_work

say "logs: only JSON lines, no errors, no sign-ins"
part check_logs api-1 api-2 worker-1 worker-2

restart_in_the_middle() {
  say "2. everything stops in the middle of work, and one copy starts again with nothing kept"
  tools two_copies.py prepare_deliveries
  sleep 3    # until what the preparation caused is sent
  tools every_call.py remember_answers
  quiet=$(waiting)
  tools two_copies.py request_under_way &
  request=$!
  tools two_copies.py slow_deliveries
  stop_everything
  interrupted
  wait "$request"
  export COPIES=1
  start api-1 serve; start worker-1 worker
  ready api-1 worker-1
  tools two_copies.py after_stop
  tools two_copies.py request_kept
  tools every_call.py same_answers
  check_logs api-1 worker-1
}
part restart_in_the_middle
export COPIES=1

copied_database() {
  say "3. a database of today's version, 0038, that belongs to another user, with everything from above in it"
  stop_everything
  sql -v secret="$TEST_SECRET" <<'SQL'
CREATE ROLE owner_today LOGIN PASSWORD :'secret';
CREATE DATABASE today OWNER owner_today;
CREATE DATABASE commit_copy OWNER commit;
SQL
  {
    docker exec commit-pods-db pg_dump -U postgres --schema-only --no-owner --no-acl -t public._sqlx_migrations commit
    echo 'SET search_path = public, pg_catalog;'
    for file in "$repo"/migrations/00[0-2]?_*.sql "$repo"/migrations/003[0-8]_*.sql; do
      echo 'BEGIN;'; cat "$file"; echo; echo 'COMMIT;'
    done
  } | sql -d today -U owner_today >/dev/null
  {
    echo "SELECT format('TRUNCATE %s', string_agg(format('%I.%I', schemaname, tablename), ', ')) FROM pg_tables WHERE schemaname IN ('commit', 'commit_private') \\gexec"
    docker exec commit-pods-db pg_dump -U postgres --data-only --disable-triggers commit
    echo 'DELETE FROM public._sqlx_migrations WHERE version > 38;'
  } | sql -d today >/dev/null
  before=$(contents today)
  [ "$(contents commit)" = "$before" ]
  echo "   $(wc -l <<<"$before") tables, $(awk -F'|' '{ rows += $2 } END { print rows }' <<<"$before") rows"

  say "   copied without owners and rights into an empty database, then migrate twice"
  docker exec commit-pods-db sh -c 'pg_dump -U postgres --no-owner --no-acl today | psql -X -q -v ON_ERROR_STOP=1 -U commit commit_copy' >/dev/null
  TEST_DATABASE=commit_copy
  for turn in first second; do
    migrate
    rights commit_copy
    [ "$(contents commit_copy)" = "$before" ]
    [ "$(sql -d commit_copy -c 'SELECT max(version) FROM public._sqlx_migrations WHERE success')" = "$(ls "$repo"/migrations/0*.sql | wc -l | tr -d ' ')" ]
    echo "   the $turn time: nothing lost or changed, the rights are set"
  done

  say "   one copy runs on it, and sends nothing a second time"
  start api-1 serve; start worker-1 worker
  ready api-1 worker-1
  tools every_call.py same_answers
  tools every_call.py deliveries
  check_logs api-1 worker-1
}
part copied_database
TEST_DATABASE=commit_copy

crash_in_the_middle() {
  say "4. the copy crashes in the middle of work, and starts again with nothing kept"
  tools every_call.py remember_answers
  quiet=$(waiting)
  tools two_copies.py slow_deliveries
  docker kill commit-pods-api-1 commit-pods-worker-1 >/dev/null
  docker rm commit-pods-api-1 commit-pods-worker-1 >/dev/null
  interrupted
  start api-1 serve; start worker-1 worker
  ready api-1 worker-1
  tools two_copies.py after_kill
  tools every_call.py same_answers
  check_logs api-1 worker-1
}
part crash_in_the_middle
[ "$failed" = 0 ]
