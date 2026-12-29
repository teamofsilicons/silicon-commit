"""What a page of the website asks for, for ../measure.sh, and how often Commit then asked our other services."""
import concurrent.futures
import sys

from client import at_stand_in, call, expect
from stand_in import ACCOUNTS, FAY

PARTS = {"sign-in": "accounts.test/v1/oauth/introspect", "teams": "organizations.test/",
         "permission for Contacts": "accounts.test/v1/proofs/", "Contacts": "contacts.test/"}


def at_once(requests):
    with concurrent.futures.ThreadPoolExecutor(len(requests)) as pool:
        for reply in [pool.submit(call, 1, *request) for request in requests]:
            expect(reply.result(), 200)


def reads():
    at_once([("GET", "/todos", FAY)] * 10)


def people():
    ids = [who["id"] for who in ACCOUNTS if who is not FAY]
    reply = call(1, "POST", "/people/resolve", FAY, {"ids": ids})
    if reply.status == 405:  # an image from before that call
        at_once([("GET", "/people/resolve?id=" + name, FAY) for name in ids])
    else:
        assert len(expect(reply, 200)["people"]) == len(ids), reply


def warm_up():
    """Afterwards Commit has seen everybody, and nothing has to be read for the first time."""
    expect(call(1, "GET", "/todos", FAY), 200)
    expect(call(1, "PUT", "/contacts/connection", FAY, {"enabled": True}), 200)
    people()
    at_stand_in("/test/delay", {"check": 0.3})


if __name__ == "__main__":
    before = at_stand_in("/test/calls")["asked"]
    globals()[sys.argv[1]]()
    after = at_stand_in("/test/calls")["asked"]
    for name, start in PARTS.items():
        asked = sum(number - before.get(path, 0) for path, number in after.items() if path.startswith(start))
        print(f"   asked about {name}: {asked}")
