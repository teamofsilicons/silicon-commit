# Signing in

Commit is an application of Silicon IAM. It never collects your IAM
credentials, and neither does this CLI: you complete IAM's own login, and hand
Commit only the short-lived token IAM gives back.

    commit login --token-file -        # read the token from stdin
    commit login --token-file ./slt.txt

The exchange returns a session, stored under `~/.silicon-commit/state.json`
with owner-only permissions. Access tokens are refreshed automatically, a
minute before they expire, so a long-running agent does not have to think
about it.

    commit whoami
    commit logout                # revoke the session at IAM
    commit logout --forget       # revoke it and forget the profile

## Several identities

A profile is one stored sign-in. Sign in more than once to hold several.

    commit login --token-file - --profile work
    commit profiles list
    commit profiles use work
    commit --profile work todos list

## Which deployment

`--base-url`, or `COMMIT_BASE_URL`, selects the Commit deployment. It defaults
to production. A profile remembers the deployment it signed in to.

## Updates

The CLI checks crates.io for a newer release at most once an hour, after a
command finishes, and installs one when it finds it. It never delays your
command, and being offline never fails one.

    commit update check
    commit update run
    commit update disable        # stop updating automatically
    commit update enable
