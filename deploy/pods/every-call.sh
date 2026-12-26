#!/bin/bash
# Makes every API call of Commit at least once, against two copies of the pod image: the normal case, without a sign-in,
# with somebody else's sign-in and with wrong input. Also messages from Silicon Accounts and the worker's timed work.
# Needs only Docker. See README.md.
#
#   deploy/pods/every-call.sh                    builds the image first
#   IMAGE=commit:abc deploy/pods/every-call.sh   takes this one
. "$(dirname "$0")/test/stack.sh"

start_surroundings
migrate
start api-1 serve; start api-2 serve; start worker-1 worker; start worker-2 worker
ready api-1 api-2 worker-1 worker-2

say "every call"
tools every_call.py

say "timed work: webhooks that were delivered 40 days ago are deleted, newer ones stay"
delivered() { sql -d commit -c "SELECT count(*) FROM commit.outbox_events WHERE status = 'delivered'"; }
total=$(delivered)
[ "$total" -gt 1 ]
sql -d commit <<'SQL'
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

say "logs: only JSON lines, no errors, no sign-ins"
check_logs api-1 api-2 worker-1 worker-2
