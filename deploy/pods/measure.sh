#!/bin/bash
# Measures one API copy and one worker with nothing to do: memory, processor time and database statements a minute. Then
# what two typical things of a page cost: ten reads at once, and the names of ten people. Each program gets a quarter of a
# processor and 128 MB. Takes about five minutes. Needs only Docker. See README.md.
#
#   deploy/pods/measure.sh                    builds the image first
#   IMAGE=commit:abc deploy/pods/measure.sh   takes this one
. "$(dirname "$0")/test/stack.sh"

small=(--cpus 0.25 --memory 128m --memory-swap 128m)
# The program's own numbers, read from beside it: processor ticks (100 a second) and memory in kB.
numbers() {
  docker run --rm --pid "container:commit-pods-$1" python:3.13-slim sh -c \
    "awk '{print \$14 + \$15}' /proc/1/stat; awk '/^VmRSS/{print \$2} /^VmHWM/{print \$2}' /proc/1/status" | tr '\n' ' '
}
statements() {
  sql -d commit -c "SELECT coalesce(sum(calls), 0) FROM pg_stat_statements(false) s JOIN pg_roles r ON r.oid = s.userid WHERE rolname = 'commit_$1'"
}

start_surroundings
migrate
sql -d commit -c 'CREATE EXTENSION pg_stat_statements'
start api-1 serve "${small[@]}"; start worker-1 worker "${small[@]}" -e COMMIT_MAINTENANCE_INTERVAL_SECONDS=3600
ready api-1 worker-1

say "two quiet minutes"
sleep 120
for name in api worker; do
  read -r "ticks_$name" rss peak <<<"$(numbers "$name-1")"
  echo "   $name: $((rss / 1024)) MB of memory, $((peak / 1024)) MB at most"
  printf -v "calls_$name" '%s' "$(statements "$name")"
done
sleep 60
for name in api worker; do
  read -r ticks _ <<<"$(numbers "$name-1")"
  before=ticks_$name; calls=calls_$name
  echo "   $name: $(((ticks - ${!before}) * 10)) ms of processor time and $(($(statements "$name") - ${!calls})) database statements in a minute"
done

cost() { # cost WHAT
  local before
  before=$(statements api)
  tools load.py "$1"
  echo "   database statements: $(($(statements api) - before))"
}
say "ten reads of the same person at once"
tools load.py warm_up >/dev/null
cost reads
say "the names of ten people"
cost people
