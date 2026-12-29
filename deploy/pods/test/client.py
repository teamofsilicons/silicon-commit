"""Calls to the copies of Commit under test, as people, Silicons and Silicon Accounts make them."""
import hashlib
import hmac
import http.client
import json
import os
import ssl
import time
import uuid

import stand_in

SECRET = "whsec_" + os.environ["TEST_SECRET"]
TOKENS = {}
PREFIX = os.environ.get("TEST_PREFIX", "/v1")


class Reply:
    def __init__(self, status, headers, raw):
        self.status, self.headers, self.raw = status, headers, raw
        try:
            self.body = json.loads(raw) if raw else None
        except ValueError:
            self.body = None

    @property
    def code(self):
        error = self.body.get("error") if isinstance(self.body, dict) else None
        return error.get("code") if isinstance(error, dict) else None

    def __repr__(self):
        return f"{self.status} {self.raw[:400].decode(errors='replace')}"


def send(host, method, path, headers, raw=None, timeout=20, port=8080):
    connection = http.client.HTTPConnection(host, port, timeout=timeout)
    try:
        connection.request(method, path, raw, headers)
        response = connection.getresponse()
        return Reply(response.status, {k.lower(): v for k, v in response.getheaders()}, response.read())
    finally:
        connection.close()


def call(copy, method, path, who=None, body=None, **headers):
    """One API call to copy 1 or 2 (`/todos` is `/v1/todos`), signed in as `who`."""
    sent = {"content-type": "application/json", "idempotency-key": uuid.uuid4().hex}
    if who:
        if who["uuid"] not in TOKENS:
            TOKENS[who["uuid"]] = stand_in.token(who)
        sent["authorization"] = "Bearer " + TOKENS[who["uuid"]]
    sent |= {name.replace("_", "-"): value for name, value in headers.items()}
    raw = json.dumps(body).encode() if body is not None else None
    return send(f"commit-pods-api-{copy}", method, PREFIX + path, {k: v for k, v in sent.items() if v is not None}, raw)


def expect(reply, status, code=None):
    assert reply.status == status and (code is None or reply.code == code), f"expected {status} {code or ''}, got {reply}"
    return reply.body


def accounts_event(event_type, who, **data):
    return {"event_id": "evt_" + uuid.uuid4().hex, "type": event_type, "app_id": "commit", "data": {"uuid": who["uuid"], **data},
            "occurred_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())}


def webhook(copy, event, secret=SECRET, sent_at=None):
    """A message from Silicon Accounts."""
    raw, at = json.dumps(event).encode(), str(int(sent_at or time.time()))
    signature = hmac.new(secret.encode(), at.encode() + b"." + raw, hashlib.sha256).hexdigest()
    return send(f"commit-pods-api-{copy}", "POST", "/webhook/",
                {"content-type": "application/json", "x-accounts-timestamp": at, "x-accounts-signature": "v1=" + signature}, raw)


def at_stand_in(path, body=None):
    """Asks the stand-in what it saw, or tells it how slow to be."""
    context = ssl.create_default_context(cafile="/shared/web-ca.pem")
    connection = http.client.HTTPSConnection("mail.test", 443, timeout=10, context=context)
    try:
        connection.request("POST" if body else "GET", path, json.dumps(body).encode() if body else None)
        return json.loads(connection.getresponse().read())
    finally:
        connection.close()


def calls(kind):
    """What arrived at Postmark ("email") or at the Silicon's webhook ("webhook") so far: key and sender."""
    return [(key, sender) for what, key, sender in at_stand_in("/test/calls")["calls"] if what == kind]


def until(what, condition, seconds=60):
    end = time.time() + seconds
    while True:
        result = condition()
        if result:
            return result
        assert time.time() < end, f"after {seconds} seconds still not: {what}"
        time.sleep(0.3)
