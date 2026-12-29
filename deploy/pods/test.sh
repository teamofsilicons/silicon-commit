#!/bin/bash
# Tests a finished image: every API call, a restart and a copied database, then two copies together. Ends with 0 only if everything passed.
#
#   deploy/pods/test.sh IMAGE
set -uo pipefail
cd "$(dirname "$0")" || exit 1
failed=0
echo "=== every-call (/api/v1)"
TEST_PREFIX=/api/v1 ./every-call.sh "${1:-}" || failed=1
for part in every-call two-copies; do
  echo; echo "=== $part"
  "./$part.sh" "${1:-}" || failed=1
done
echo; [ "$failed" = 0 ] && echo "=== all passed" || echo "=== something failed"
exit "$failed"
