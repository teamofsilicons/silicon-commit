"""The checks of ../two-copies.sh, one step per call: `two_copies.py STEP`. The script starts and stops the copies between them.
../every-call.sh uses those about work that is interrupted, with one copy too.
"""
import collections
import json
import os
import pathlib
import sys
import threading
import time
import uuid
from http.client import HTTPException

from client import TOKENS, accounts_event, at_stand_in, call, calls, expect, send, until, webhook
from stand_in import ADA, BEA, CLEO, DORA, ELI, SCOUT

NOTES = pathlib.Path("/tmp/notes.json")  # what one step keeps for a later one
DELIVERIES = 24
COPIES = int(os.environ.get("COPIES", "2"))


def note(**values):
    known = json.loads(NOTES.read_text()) if NOTES.exists() else {}
    NOTES.write_text(json.dumps(known | values))
    return known | values


def health():
    for name in ("api-1", "api-2", "worker-1", "worker-2"):
        for path in ("/health", "/healthz"):
            reply = send("commit-pods-" + name, "GET", path, {})
            assert reply.status == 200 and reply.raw == b"ok"
        assert expect(send("commit-pods-" + name, "GET", "/readyz", {}), 200) == {"status": "ready"}
    assert len(expect(call(1, "GET", "/version"), 200)["commit"]) in (7, 40), "the image does not say which commit it is"


def shared():
    """Copy 2 sees at once what copy 1 saved, and the same sign-in works at both."""
    todo = expect(call(1, "POST", "/todos", ADA, {"title": "Written at copy 1", "assigned_to": BEA["id"]}), 201)
    assert expect(call(2, "GET", f"/todos/{todo['id']}", ADA), 200)["title"] == "Written at copy 1"
    expect(call(2, "PATCH", f"/todos/{todo['id']}", ADA, {"title": "Changed at copy 2"}), 200)
    assert expect(call(1, "GET", f"/todos/{todo['id']}", BEA), 200)["title"] == "Changed at copy 2"
    # The same change sent to both copies at the same moment is made once.
    key, replies = uuid.uuid4().hex, []
    body = {"title": "Sent twice", "assigned_to": ADA["id"]}
    both = [threading.Thread(target=lambda n=n: replies.append(call(n, "POST", "/todos", ADA, body, idempotency_key=key)))
            for n in (1, 2, 1, 2)]
    [thread.start() for thread in both]
    [thread.join() for thread in both]
    made = {expect(reply, 201)["id"] for reply in replies if reply.status != 409}
    assert len(made) == 1, replies
    listed = expect(call(2, "GET", "/todos?limit=100", ADA), 200)["items"]
    assert sum(item["title"] == "Sent twice" for item in listed) == 1
    # Another app acts for Ada with a proof.
    for copy in (1, 2):
        expect(call(copy, "GET", "/todos", authorization="Proof sap_" + ADA["uuid"]), 200)
    note(todo=todo["id"])


def ended():
    """Silicon Accounts tells copy 1 that a sign-in ended. The stand-in keeps saying that it is fine, so copy 2 can only know
    it from what copy 1 saved."""
    for who, kind in ((CLEO, "membership.signed_out"), (ELI, "account.deleted")):
        for copy in (1, 2):
            expect(call(copy, "GET", "/me", who), 200)
        event = accounts_event(kind, who)
        assert expect(webhook(1, event), 200)["applied"] is True
        expect(call(2, "GET", "/me", who), 401, ENDED[who["id"]])
        assert expect(webhook(2, event), 200)["applied"] is False, "the same message counted twice"
    note(ended={who["uuid"]: TOKENS[who["uuid"]] for who in (CLEO, ELI)})
    still_ended()


ENDED = {CLEO["id"]: "session_ended", ELI["id"]: "account_deleted"}


def still_ended():
    """The same sign-ins as before: a new one would count again."""
    TOKENS.update(note()["ended"])
    for who in (CLEO, ELI):
        for copy in (1, 2):
            expect(call(copy, "GET", "/me", who), 401, ENDED[who["id"]])


def prepare_deliveries():
    """Bea wants emails about new todos, Scout wants a webhook about every change of the todos it gave to somebody."""
    prefs = dict.fromkeys(("project_completed", "project_updates", "task_completed"), False)
    expect(call(1, "PUT", "/email-settings", BEA, {"email": "bea@example.test", "enabled": True, "task_assigned": True, **prefs}), 200)
    settings = {"webhook_url": "https://hook.test/scout", "todo_list_subscription": {"scope": "any_update"}}
    expect(call(1, "PUT", "/notification-settings", SCOUT, settings, if_match='"0"'), 200)
    todo = expect(call(1, "POST", "/todos", SCOUT, {"title": "Watched", "assigned_to": ADA["id"]}), 201)
    note(watched=todo["id"])


def make_deliveries(count):
    """One webhook and one email each, from every copy."""
    watched = note()["watched"]
    for number in range(count):
        copy = number % COPIES + 1
        expect(call(copy, "PATCH", f"/todos/{watched}", ADA, {"status": ("in_progress", "blocked")[number % 2]}), 200)
        expect(call(copy, "POST", "/todos", ADA, {"title": f"For Bea {uuid.uuid4().hex[:6]}", "assigned_to": BEA["id"]}), 201)


def arrived(count, repeats=0):
    """Waits until `count` new webhooks and emails came, then a little longer for one too many."""
    before = note()
    for kind in ("webhook", "email"):
        seen = lambda: calls(kind)[before[kind]:]
        until(f"{count} of kind {kind}", lambda: len({key for key, _ in seen()}) >= count, 90)
    time.sleep(4)
    for kind in ("webhook", "email"):
        keys = collections.Counter(key for key, _ in calls(kind)[before[kind]:])
        senders = collections.Counter(sender for _, sender in calls(kind)[before[kind]:])
        assert len(keys) == count, f"{len(keys)} different ones of kind {kind}, expected {count}"
        twice = sum(keys.values()) - count
        print(f"   {kind}: {count}, sent twice: {twice}, by worker: {sorted(senders.values())}")
        assert twice <= repeats, f"{twice} of kind {kind} were sent twice"


def mark():
    note(webhook=len(calls("webhook")), email=len(calls("email")))


def once():
    prepare_deliveries()
    time.sleep(3)  # the first todo of Scout may already cause one
    mark()
    make_deliveries(DELIVERIES)
    arrived(DELIVERIES)


def change_watched():
    """One change that Scout hears about. Returns how long its webhook took."""
    before, start = len(calls("webhook")), time.time()
    number = note().get("changes", 0) + 1
    note(changes=number)
    expect(call(1, "PATCH", f"/todos/{note()['watched']}", ADA, {"status": ("blocked", "in_progress")[number % 2]}), 200)
    until("the webhook", lambda: len(calls("webhook")) > before, 40)
    return time.time() - start


def wakes():
    """After six quiet seconds the workers rest for up to 30 seconds, and are woken at once."""
    time.sleep(6)
    needed = change_watched()
    print(f"   a webhook arrived after {needed:.1f} seconds")
    assert needed < 3


def retries():
    """Three failed tries: the next ones come when they are due (1, 2 and 4 seconds at most), not at the next slow look."""
    before = len(calls("webhook"))
    at_stand_in("/test/busy", {"webhook": 3})
    start = time.time()
    change_watched()
    until("the fourth try", lambda: len(calls("webhook")) == before + 4, 40)
    print(f"   the fourth try came after {time.time() - start:.1f} seconds")
    assert time.time() - start < 14
    assert len({key for key, _ in calls("webhook")[before:]}) == 1, "a new key for the same webhook"


def not_listening():
    """The script just closed the connections that hear about new work."""
    needed = change_watched()
    print(f"   a webhook arrived after {needed:.1f} seconds")
    time.sleep(8)
    assert change_watched() < 3, "the workers do not listen again"


def slow_deliveries():
    """Leaves many slow deliveries waiting and returns while the first ones are under way."""
    mark()
    before = note()
    at_stand_in("/test/delay", {"email": 1.5, "webhook": 1.5})
    make_deliveries(12)
    until("a webhook and an email under way", lambda: all(len(calls(kind)) > before[kind] for kind in ("webhook", "email")))


def request_under_way():
    """Dora's requests take seven seconds. The script stops the API while this one runs, and it is answered all the same."""
    note(late=expect(call(1, "POST", "/todos", DORA, {"title": "Asked before the stop", "assigned_to": DORA["id"]}), 201)["id"])


def request_kept():
    expect(call(1, "GET", f"/todos/{note()['late']}", DORA), 200)


def after_stop():
    arrived(12)


def after_kill():
    # What was being sent at that moment is sent again: up to three webhooks and one email.
    arrived(12, repeats=3)
    at_stand_in("/test/delay", {"email": 0.1, "webhook": 0.2})


def traffic():
    """Twenty seconds of requests the way a load balancer spreads them: only to copies whose /readyz is good. Meanwhile the
    script stops copy 1. Dora's requests take seven seconds, so some are under way at that moment."""
    end, ready, lock = time.time() + 20, {1: True, 2: True}, threading.Lock()
    done, problems, seen = collections.Counter(), [], collections.Counter()

    def probe(copy):
        while time.time() < end:
            try:
                status = send(f"commit-pods-api-{copy}", "GET", "/readyz", {}, timeout=2).status
            except OSError:
                status = 0
            ready[copy] = status == 200
            with lock:
                seen[copy, status] += 1
            time.sleep(0.5)

    def ask(number, who, pause):
        turn = number
        while time.time() < end:
            turn += 1
            copies = [copy for copy in (1, 2) if ready[copy]]
            copy = copies[turn % len(copies)]
            try:
                if turn % 5 == 0 and who is ADA:
                    reply = call(copy, "POST", "/todos", who, {"title": "In between", "assigned_to": who["id"]})
                else:
                    reply = call(copy, "GET", "/todos?limit=5", who)
                bad = None if reply.status in (200, 201) else repr(reply)
            except (OSError, ValueError, HTTPException) as error:
                bad = repr(error)
            with lock:
                done[copy, who["id"]] += 1
                if bad:
                    problems.append((copy, bad))
            time.sleep(pause)

    threads = [threading.Thread(target=probe, args=(copy,)) for copy in (1, 2)]
    threads += [threading.Thread(target=ask, args=(number, ADA, 0.05)) for number in range(4)]
    threads += [threading.Thread(target=ask, args=(number, DORA, 0)) for number in range(6)]
    [thread.start() for thread in threads]
    [thread.join() for thread in threads]
    print(f"   {sum(done.values())} requests, failed: {len(problems)}, by copy and person: {dict(done)}")
    assert done, "nobody asked for anything"
    assert not problems, problems[:5]
    assert seen[1, 503] > 0, f"copy 1 never said that it is stopping: {dict(seen)}"
    assert seen[1, 0] > 0, f"copy 1 never ended: {dict(seen)}"
    assert seen[2, 200] == sum(count for (copy, _), count in seen.items() if copy == 2), "copy 2 was not ready all the time"


def kept():
    """After both copies started again with nothing kept."""
    known = note()
    for copy in (1, 2):
        assert expect(call(copy, "GET", f"/todos/{known['todo']}", ADA), 200)["title"] == "Changed at copy 2"
    still_ended()


if __name__ == "__main__":
    globals()[sys.argv[1]]()
