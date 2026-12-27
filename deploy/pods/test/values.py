"""Prints the settings of one program for the test, each ending in a zero byte: `values.py serve | worker | migrate`.

The names are exactly those deploy/pod.yaml gives this program, so a name missing there shows up as a program that does
not start.
"""
import os
import pathlib
import sys

import yaml

SECRET = os.environ["TEST_SECRET"]


def database(user):
    return f"postgres://{user}:{SECRET}@db.test:5432/{os.environ.get('TEST_DATABASE', 'commit')}" \
           "?sslmode=verify-full&sslrootcert=/certificates/rds.pem"


VALUES = {
    "COMMIT_ENVIRONMENT": "production",
    "SILICON_COMMIT_BACKEND_URL": "https://backend.commit.test",
    "SILICON_ACCOUNTS_BACKEND_URL": "https://accounts.test",
    "SILICON_CONTACTS_BACKEND_URL": "https://contacts.test",
    "SILICON_ORGANIZATIONS_BACKEND_URL": "https://organizations.test",
    "COMMIT_SCHEMA_OWNER": "commit",
    "COMMIT_API_DATABASE_ROLE": "commit_api",
    "COMMIT_WORKER_DATABASE_ROLE": "commit_worker",
    "COMMIT_PROOF_ISSUERS": "commit.todos.list=interface",
    "COMMIT_REPORT_RECIPIENTS": "one@example.test,two@example.test",
    "COMMIT_DATABASE_MAX_CONNECTIONS": "5",
    "COMMIT_LOG": "silicon_commit=info",
    "COMMIT_API_DATABASE_URL": database("commit_api"),
    "COMMIT_WORKER_DATABASE_URL": database("commit_worker"),
    "COMMIT_MIGRATOR_DATABASE_URL": database("commit"),
    "COMMIT_APP_SECRET": "test-app-secret",
    "COMMIT_ACCOUNTS_WEBHOOK_SECRET": "whsec_" + SECRET,
    "COMMIT_POSTMARK_SERVER_TOKEN": "test-postmark-token",
}


def settings(pod, program):
    names = {name: name for name in pod["env"]}
    if program == "worker":
        [worker] = pod["workers"]
        names |= worker["secrets"]
    elif program == "migrate":
        names |= {name: name for name in pod["migrate_secrets"]}
    else:
        names |= {name: name for name in pod["secrets"]}
    result = {name: VALUES[stored] for name, stored in names.items()}
    if program == "worker":
        # The one difference to a real worker: only a test process may send its emails to another address than Postmark's.
        # Old data is looked for every few seconds instead of every hour.
        result |= {"COMMIT_ENVIRONMENT": "test", "COMMIT_TEST_EMAIL_URL": "https://mail.test/email",
                   "COMMIT_MAINTENANCE_INTERVAL_SECONDS": "3"}
    return result


if __name__ == "__main__":
    pod = yaml.safe_load(pathlib.Path("/test/pod.yaml").read_text())
    for name, value in settings(pod, sys.argv[1]).items():
        sys.stdout.write(f"{name}={value}\0")
