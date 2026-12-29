# Everything Commit needs around it, in throwaway containers. Sourced by the scripts next to this folder,
# never run on its own.
#
# Every name starts with commit-pods-, no port is opened on this computer, and everything is removed at the end, also after
# a failure. The first argument of the script names the image.
set -Eeuo pipefail

IMAGE=${1:-}
if [ -z "$IMAGE" ] || ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
  echo "usage: $0 IMAGE, an image that exists on this computer${IMAGE:+ ($IMAGE does not)}" >&2
  exit 2
fi

pods=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
repo=$(cd "$pods/../.." && pwd)
containers=(api-1 api-2 worker-1 worker-2 migrate db tools)

remove_everything() {
  docker rm -fv "${containers[@]/#/commit-pods-}" >/dev/null 2>&1 || true
  docker network rm commit-pods-net >/dev/null 2>&1 || true
  docker volume rm commit-pods-shared commit-pods-certificates >/dev/null 2>&1 || true
}

finish() {
  local status=$?
  if [ "$status" != 0 ]; then
    for name in "${containers[@]}"; do
      docker inspect "commit-pods-$name" >/dev/null 2>&1 || continue
      echo "--- the last lines of commit-pods-$name"
      docker logs --tail 25 "commit-pods-$name" 2>&1 | cut -c1-500
    done
  fi
  remove_everything
  [ "$status" = 0 ] && echo "PASSED" || echo "FAILED"
  exit "$status"
}

say() { echo; echo "== $*"; }
tools() { docker exec -e TEST_PREFIX="${TEST_PREFIX:-/v1}" -e TEST_DATABASE="${TEST_DATABASE:-commit}" -e COPIES="${COPIES:-2}" commit-pods-tools python3 -u "/test/$1" "${@:2}"; }
sql() { docker exec -i commit-pods-db psql -X -q -A -t -v ON_ERROR_STOP=1 -U postgres "$@"; }

# What the two database users may do and may not do. Fails at the first difference.
rights() { sql -d "$1" -v api_role=commit_api -v worker_role=commit_worker <"$repo/tests/postgres_runtime_grants.sql" >/dev/null; }

wait_for() { # wait_for DESCRIPTION COMMAND...
  local try what=$1; shift
  for try in $(seq 120); do "$@" >/dev/null 2>&1 && return 0; sleep 0.5; done
  echo "gave up waiting for $what"; return 1
}

start_surroundings() {
  trap finish EXIT
  trap 'echo "failed at line $LINENO of ${BASH_SOURCE[0]##*/}: $BASH_COMMAND" >&2' ERR
  trap 'exit 130' INT TERM
  remove_everything
  docker network create commit-pods-net >/dev/null
  docker volume create commit-pods-shared >/dev/null
  docker volume create commit-pods-certificates >/dev/null
  TEST_SECRET=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')

  # The stand-in for Silicon Accounts, Organizations, Postmark and a Silicon's webhook. The checks run in it too.
  docker create --name commit-pods-tools --network commit-pods-net -e TEST_SECRET="$TEST_SECRET" \
    -v commit-pods-shared:/shared -v commit-pods-certificates:/certificates \
    --network-alias accounts.test --network-alias organizations.test --network-alias contacts.test \
    --network-alias mail.test --network-alias hook.test \
    python:3.13-slim sh -c 'pip install -q --root-user-action=ignore pyyaml==6.0.3 && exec python3 /test/stand_in.py' >/dev/null
  docker cp -q "$pods/test" commit-pods-tools:/test
  docker cp -q "$repo/deploy/pod.yaml" commit-pods-tools:/test/pod.yaml
  docker cp -q "$repo/src/api/mod.rs" commit-pods-tools:/test/router.rs
  docker start commit-pods-tools >/dev/null
  wait_for "the stand-in" docker exec commit-pods-tools test -f /shared/ready

  docker run -d --name commit-pods-db --network commit-pods-net --network-alias db.test -v commit-pods-shared:/shared:ro \
    -e POSTGRES_PASSWORD="$TEST_SECRET" --entrypoint sh postgres:18-alpine -c '
      install -o postgres -m 600 /shared/db.key /tmp/db.key
      exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file=/shared/db.crt -c ssl_key_file=/tmp/db.key \
        -c shared_preload_libraries=pg_stat_statements' >/dev/null
  wait_for "the database" docker exec commit-pods-db pg_isready -h 127.0.0.1 -U postgres
  # As the infrastructure makes it: an empty database that belongs to `commit`, and two users without any rights.
  sql -v secret="$TEST_SECRET" <<'SQL'
CREATE ROLE commit LOGIN PASSWORD :'secret';
CREATE ROLE commit_api LOGIN PASSWORD :'secret';
CREATE ROLE commit_worker LOGIN PASSWORD :'secret';
CREATE DATABASE commit OWNER commit;
SQL
}

# The options of a pod: nothing can be written except /tmp, no special rights, the memory limit of pod.yaml, and exactly the
# settings and secrets that pod.yaml gives this program.
pod_options() {
  local setting
  options=(--network commit-pods-net --read-only --tmpfs /tmp --user 65532:65532 --cap-drop ALL
    --security-opt no-new-privileges --memory 256m --stop-timeout 30 --entrypoint /server
    -v commit-pods-certificates:/certificates:ro -v commit-pods-shared:/shared:ro -e SSL_CERT_FILE=/shared/web-ca.pem)
  while IFS= read -r -d '' setting; do options+=(-e "$setting"); done < <(tools values.py "$1")
  [ "${options[${#options[@]}-1]}" != SSL_CERT_FILE=/shared/web-ca.pem ]
}

migrate() { pod_options migrate; docker run --rm --name commit-pods-migrate "${options[@]}" "$IMAGE" migrate; }

start() { # start NAME PROGRAM [more docker options]
  pod_options "$2"
  docker run -d --name "commit-pods-$1" "${options[@]}" "${@:3}" "$IMAGE" "$2" >/dev/null
}

ready() { # ready NAME...
  local name
  for name in "$@"; do
    wait_for "$name" docker exec commit-pods-tools python3 -c \
      "import urllib.request as u; u.urlopen('http://commit-pods-$name:8080/readyz')"
  done
}

check_logs() { # no errors, and nothing private in the logs of these copies
  local name
  for name in "$@"; do docker logs "commit-pods-$name" 2>&1; done | docker exec -i commit-pods-tools python3 /test/logs.py
}
