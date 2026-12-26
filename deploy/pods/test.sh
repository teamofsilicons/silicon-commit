#!/bin/bash
# Tests a finished image: two copies together, then every API call. Ends with 0 only if everything passed.
#
#   deploy/pods/test.sh IMAGE
set -uo pipefail
cd "$(dirname "$0")" || exit 1
failed=0
for part in two-copies every-call; do
  echo; echo "=== $part"
  "./$part.sh" "${1:-}" || failed=1
done
echo; [ "$failed" = 0 ] && echo "=== all passed" || echo "=== something failed"
exit "$failed"
