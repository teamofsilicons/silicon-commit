"""Reads the logs of all copies: every line is JSON, none is an error, none holds a sign-in or a password."""
import json
import os
import sys

lines = [line for line in sys.stdin.read().splitlines() if line.strip()]
assert lines, "no logs at all"
for line in lines:
    entry = json.loads(line)
    assert entry["level"] in ("INFO", "WARN"), line
    for private in (os.environ["TEST_SECRET"], "eyJ", "sap_", "test-app-secret", "test-postmark-token", "@example.test"):
        assert private not in line, f"a private value ({private[:4]}…) in the log line of {entry['target']}"
warnings = {entry["fields"].get("message") for entry in map(json.loads, lines) if entry["level"] == "WARN"}
print(f"   {len(lines)} lines, warnings: {sorted(map(str, warnings)) or 'none'}")
