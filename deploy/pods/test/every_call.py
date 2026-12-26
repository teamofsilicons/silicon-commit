"""Every API call at least once over HTTP, for ../every-call.sh: without a sign-in, with wrong input, with somebody else's
sign-in, and then the normal case. Calls go to both copies in turn.

The list of calls comes from the openapi.yaml that Commit itself serves, and from the router's source. A call without a case
here, or one missing in openapi.yaml, makes the test fail.
"""
import collections
import json
import os
import pathlib
import re
import sys
import time
import uuid

import yaml

from client import TOKENS, accounts_event, call, calls, send, until, webhook
from stand_in import FAY, GUS, HAL, JUN, PHOTO, ROBO, TEAM

MARK = "private-" + uuid.uuid4().hex[:10]  # part of everything Fay writes; nobody else may ever read it
PUBLIC = "public"                          # no sign-in needed
SAME = "same"                              # the answer is the same for everybody who is signed in
OLD_NAMES = {}                             # canonical call: the older name of the same call
COPIES = int(os.environ.get("COPIES", "2"))
ANSWERS = pathlib.Path("/tmp/answers.json")
problems, covered, checks = [], set(), collections.Counter()
turn = 0


def ask(method, path, who, body=None, **headers):
    global turn
    turn += 1
    return call(turn % COPIES + 1, method, path, who, body, **headers)


def check(what, reply, allowed, secret=True):
    allowed = allowed if isinstance(allowed, tuple) else (allowed,)
    checks["checks"] += 1
    if reply.status not in allowed:
        problems.append(f"{what}: expected {'/'.join(map(str, allowed))}, got {reply}")
    elif secret and MARK.encode() in reply.raw:
        problems.append(f"{what}: shows what belongs to somebody else: {reply}")
    elif reply.status >= 400 and not (reply.code and reply.body["error"].get("message")):
        problems.append(f"{what}: an error without a code and a message: {reply}")


def case(name, path=None, body=None, query="", who=FAY, status=200, wrong=None, stranger=404, old=False, **headers):
    """`name` is a line of openapi.yaml such as `GET /todos/{todo_id}`, `path` fills in its parameters.

    wrong     what to replace for the wrong input (path, body, query, headers) and the expected status
    stranger  what Hal gets for the same call: a status, several, SAME, or what to replace and the status
    """
    if old:
        name = OLD_NAMES.get(name, name)
    covered.add(name)
    method, template = name.split(" ")

    def reply_for(who, path=path, body=body, query=query, headers=headers, status=None):
        # A name in the path may be an id such as c:ada.
        return ask(method, template.format(**(path or {})) + query, who, body, **headers)

    if who != PUBLIC:
        check(f"{name} without a sign-in", reply_for(None), 401)
        check(f"{name} with a made-up sign-in", reply_for(None, headers=headers | {"authorization": "Bearer a.b.c"}), 401)
    asker = None if who == PUBLIC else who
    wrong = wrong or {"headers": {"x_commit_api_version": "1"}, "status": 406}
    check(f"{name} with wrong input", reply_for(asker, **wrong), wrong["status"], secret=False)
    if who != PUBLIC and stranger != SAME:
        change = stranger if isinstance(stranger, dict) else {"status": stranger}
        check(f"{name} by somebody else", reply_for(HAL, **change), change["status"])
    reply = reply_for(asker, headers=headers)
    check(f"{name}, the normal case", reply, status, secret=False)
    return reply.body if isinstance(reply.body, dict) else {}


def without_sign_in():
    for name in ("GET /version", "GET /accounts", "GET /contracts", "GET /openapi.yaml", "GET /interface"):
        case(name, who=PUBLIC)


def account_and_people():
    for name, reply in (("GET /me", None), ("GET /organizations", None)):
        case(name, stranger=200)
    own = [ask("GET", "/me", who).body["uuid"] for who in (FAY, HAL)]
    if own != [FAY["uuid"], HAL["uuid"]]:
        problems.append(f"GET /me names the wrong account: {own}")
    text = {"status": 422}
    case("GET /contacts/connection", stranger=200)
    case("PUT /contacts/connection", body={"enabled": True}, wrong={"body": {"enabled": "yes"}, **text},
         stranger={"body": {"enabled": False}, "status": 200})
    contact = {"id": GUS["id"], "name": "Gus " + MARK, "trust": 5}
    case("POST /contacts", body=contact, wrong={"body": contact | {"trust": 0}, **text}, stranger=403)
    listed = case("GET /contacts", wrong={"query": "?limit=x", **text}, stranger=200)
    if MARK not in json.dumps(listed):
        problems.append(f"GET /contacts does not show the saved contact: {listed}")
    case("GET /contacts/photos/{id}", {"id": PHOTO}, wrong={"path": {"id": "x"}, "status": 400}, stranger=403)
    case("GET /people", wrong={"query": "?limit=x", **text}, stranger=200)
    person = case("GET /people/resolve", query="?id=" + GUS["id"], wrong={"query": "?id=", **text}, stranger=200)
    if person.get("uuid") != GUS["uuid"]:
        problems.append(f"GET /people/resolve found somebody else: {person}")
    check("GET /people/resolve of nobody", ask("GET", "/people/resolve?id=c:nobody", FAY), 404)
    several = case("POST /people/resolve", body={"ids": [GUS["id"], ROBO["uuid"], "c:nobody"]}, stranger=200,
                   wrong={"body": {"ids": []}, **text})
    if several.get("not_found") != ["c:nobody"] or several["people"].get(GUS["id"]) != person or len(several["people"]) != 2:
        problems.append(f"POST /people/resolve does not show what the single call shows: {several}")
    prefs = {"email": "fay@example.test", "enabled": True, "project_completed": True, "project_updates": True,
             "task_completed": True, "task_assigned": True}
    case("PUT /email-settings", body=prefs, wrong={"body": prefs | {"email": "a b"}, **text}, stranger=200)
    check("PUT /email-settings, Hal's own", ask("PUT", "/email-settings", HAL, prefs | {"email": "hal@example.test"}), 200)
    if case("GET /email-settings", stranger=200).get("email") != "fay@example.test":
        problems.append("GET /email-settings: somebody else could change them")
    case("POST /reports", body={"message": "A made-up report " + MARK}, wrong={"body": {"message": " "}, **text}, stranger=SAME)
    silicon = {"silicon": ROBO["id"]}
    member = silicon | {"account": GUS["id"]}
    case("PUT /silicons/{silicon}/allowed-accounts/{account}", member, stranger=403,
         wrong={"path": silicon | {"account": "c:nobody"}, **text})
    allowed = case("GET /silicons/{silicon}/allowed-accounts", silicon, stranger=403, wrong={"path": {"silicon": "c:nobody"}, **text})
    if GUS["uuid"] not in json.dumps(allowed):
        problems.append(f"the allowed account is missing: {allowed}")
    case("DELETE /silicons/{silicon}/allowed-accounts/{account}", member, stranger=403,
         wrong={"path": {"silicon": "c:nobody", "account": GUS["id"]}, **text})


def boards():
    text = {"status": 422}
    first = case("POST /boards", body={"name": "Board " + MARK}, wrong={"body": {"name": " "}, **text}, stranger=SAME)
    board = {"board_id": first["id"]}
    check("POST /boards below somebody else's board", ask("POST", "/boards", HAL, {"name": "x", "parent_id": first["id"]}), 404)
    case("GET /boards", stranger=200)
    invite = {"revision": 1, "action": "invite", "subject": GUS["id"], "role": "member"}
    case("PATCH /boards/{board_id}", board, body=invite, wrong={"body": invite | {"role": "king"}, **text})
    check("PATCH /boards by a member who is no admin",
          ask("PATCH", f"/boards/{first['id']}", GUS, {"revision": 2, "action": "settings", "name": "Mine"}), 403)
    seen = case("GET /boards/{board_id}", board, wrong={"path": {"board_id": "x"}, "status": 400})
    if seen.get("revision") != 2 or MARK not in seen.get("name", ""):
        problems.append(f"the board was changed by somebody else: {seen}")
    return first["id"]


def todos(board, old):
    text, key = {"status": 422}, "todo_id"
    title = {"title": "Todo \u00fc \U0001f642 'quoted' \\ " + MARK, "assigned_to": GUS["id"], "board_id": board}
    todo = case("POST /todos", body=title, status=201, old=old, wrong={"body": title | {"title": ""}, **text},
                stranger={"body": {"title": "x", "assigned_to": ROBO["id"]}, "status": (403, 422)})
    check("POST /todos without a key", ask("POST", "/todos", FAY, title, idempotency_key=None), 400)
    path = {key: todo["id"]}
    bad_id = {"path": {key: "x"}, "status": 400}
    case("GET /todos", old=old, wrong={"query": "?status=nonsense", **text}, stranger=200)
    case("PATCH /todos/{todo_id}", path, body={"status": "in_progress"}, old=old, wrong={"body": {"status": "nonsense"}, **text})
    seen = case("GET /todos/{todo_id}", path, old=old, wrong=bad_id)
    if seen.get("status") != "in_progress" or seen.get("title") != title["title"]:
        problems.append(f"the todo is not what Fay wrote: {seen}")
    case("POST /todos/{todo_id}/notes", path, body={"body": "Note " + MARK}, status=201, old=old, wrong={"body": {"body": ""}, **text})
    notes = case("GET /todos/{todo_id}/notes", path, old=old, wrong={"query": "?limit=x", **text})
    if len(notes.get("items", [])) != 1:
        problems.append(f"expected one note: {notes}")
    # Silicons choose which changes of the todos they gave away they hear about.
    watched = ask("POST", "/todos", ROBO, {"title": "Watched " + MARK, "assigned_to": FAY["id"]}).body
    sub = "/todos/{todo_id}/notification-subscription"
    rule = {"subscription": {"scope": "specific_statuses", "statuses": ["completed"]}}
    case("PUT " + sub, {key: watched["id"]}, body=rule, who=ROBO, old=old, if_match='"0"', stranger=(403, 404),
         wrong={"body": {"subscription": {"scope": "nonsense"}}, **text})
    check("PUT a subscription without a version", ask("PUT", sub.format(todo_id=watched["id"]), ROBO, rule), 428)
    case("GET " + sub, {key: watched["id"]}, who=ROBO, old=old, stranger=(403, 404), wrong=bad_id)
    case("DELETE /todos/{todo_id}", path, status=204, old=old, wrong=bad_id)
    check("GET a deleted todo", ask("GET", f"/todos/{todo['id']}", FAY), 404)


def projects(board, old):
    text = {"status": 422}
    body = {"name": "Project " + MARK, "private": True, "silicon_ids": [ROBO["id"]], "carbon_ids": [GUS["id"]], "board_id": board}
    project = case("POST /projects", body=body, status=201, old=old, wrong={"body": body | {"name": ""}, **text},
                   stranger={"body": {"name": "x", "silicon_ids": [ROBO["id"]]}, "status": (403, 422)})
    path = {"project_id": project["id"]}
    bad_id = {"path": {"project_id": "x"}, "status": 400}
    many = {"query": "?limit=x", **text}
    case("GET /projects", old=old, wrong={"query": "?status=nonsense", **text}, stranger=200)
    case("PATCH /projects/{project_id}", path, body={"categories": ["Work"]}, old=old, wrong={"body": {"status": "nonsense"}, **text})
    if case("GET /projects/{project_id}", path, old=old, wrong=bad_id).get("name") != body["name"]:
        problems.append("the project is not what Fay wrote")
    diary = case("GET /projects/{project_id}/diary", path, old=old, wrong=bad_id)
    version = f'"{diary.get("version")}"'
    case("PUT /projects/{project_id}/diary", path, body={"markdown": "Diary " + MARK}, old=old, if_match=version,
         wrong={"body": {"markdown": 5}, **text})
    check("PUT a diary without a version", ask("PUT", f"/projects/{project['id']}/diary", FAY, {"markdown": "x"}), 428)
    check("PUT a diary over a newer one", ask("PUT", f"/projects/{project['id']}/diary", FAY, {"markdown": "x"}, if_match=version), 409)
    task = case("POST /projects/{project_id}/tasks", path, body={"title": "Task " + MARK}, status=201, old=old,
                wrong={"body": {"title": ""}, **text})
    one = path | {"task_id": task["id"]}
    bad_task = {"path": path | {"task_id": "x"}, "status": 400}
    case("POST /projects/{project_id}/tasks/{task_id}/claim", one, old=old, wrong=bad_task)
    check("claim a task a second time", ask("POST", f"/projects/{project['id']}/tasks/{task['id']}/claim", GUS), 409)
    case("PATCH /projects/{project_id}/tasks/{task_id}", one, body={"status": "in_progress"}, old=old,
         wrong={"body": {"status": "nonsense"}, **text})
    case("GET /projects/{project_id}/tasks", path, old=old, wrong=many)
    case("DELETE /projects/{project_id}/tasks/{task_id}", one, status=204, old=old, wrong=bad_task)
    linked = ask("POST", "/todos", FAY, {"title": "Linked " + MARK, "assigned_to": FAY["id"]}).body
    link = {"todo_ids": [linked["id"]], "project_ids": [project["id"]]}
    case("PUT /project-links", body=link, wrong={"body": link | {"todo_ids": []}, **text}, stranger=(403, 404))
    work = case("GET /work", query="?board_id=" + board, wrong={"query": "?status=nonsense", **text})
    if MARK not in json.dumps(work):
        problems.append(f"GET /work does not show Fay's work: {work}")
    check("GET /work without a board, by somebody else", ask("GET", "/work", HAL), 200)
    entry = {"title": "Entry " + MARK, "description": "More " + MARK}
    nothing = {"body": entry | {"title": ""}, **text}
    case("POST /projects/{project_id}/blockers", path, body=entry | {"status": "open"}, status=201, old=old, wrong=nothing)
    case("POST /projects/{project_id}/updates", path, body=entry, status=201, old=old, wrong=nothing)
    case("POST /projects/{project_id}/completion", path, body=entry, status=201, old=old, wrong=nothing)
    entries = case("GET /projects/{project_id}/entries", path, wrong=many)
    if len(entries.get("items", [])) != 3:
        problems.append(f"expected three entries: {entries}")
    versions = case("GET /projects/{project_id}/versions", path, wrong=many)
    first = versions["items"][-1]["version"]
    case("GET /projects/{project_id}/versions/{version}", path | {"version": first}, wrong={"path": path | {"version": "x"}, "status": 400})
    check("GET a version that never was", ask("GET", f"/projects/{project['id']}/versions/9999", FAY), 404)


def notifications(old):
    settings = {"webhook_url": "https://hook.test/robo", "todo_list_subscription": {"scope": "any_update"}}
    version = ask("GET", "/notification-settings", ROBO).headers.get("etag")
    by_custodian = "?silicon=" + ROBO["id"]
    case("PUT /notification-settings", body=settings, query=by_custodian, old=old, if_match=version, stranger=403,
         wrong={"body": settings | {"webhook_url": "http://hook.test/robo"}, "status": 422})
    check("PUT /notification-settings without a version", ask("PUT", "/notification-settings", ROBO, settings), 428)
    seen = case("GET /notification-settings", query=by_custodian, old=old, stranger=403, wrong={"query": "", "status": 422})
    if seen.get("webhook_url") != settings["webhook_url"]:
        problems.append(f"the notification settings are not what Fay saved: {seen}")


RULES = [{"scope": "status_updates"}, {"scope": "specific_statuses", "statuses": ["completed"]},
         {"scope": "specific_statuses", "statuses": ["completed", "canceled", "in_progress", "blocked", "yet_to_do"]},
         None, {"scope": "any_update"}]


def choices(board):
    """What a body or a filter lets people choose from: every value once, because each can take another way through the
    database. After a change the same thing is read again and has to show it."""
    def done(method, path, body=None, status=200, who=FAY, **headers):
        reply = ask(method, path, who, body, **headers)
        check(f"{method} {path} with {json.dumps(body)}", reply, status, secret=False)
        return reply.body if isinstance(reply.body, dict) else {}

    def change(path, body, status=200, who=FAY, **headers):
        """Changes and reads again: every field of `body` is there."""
        done("PATCH", path, body, status, who, **headers)
        shown = done("GET", path, who=who)
        for field, value in body.items():
            if shown.get(field) != value:
                problems.append(f"PATCH {path} with {field} = {value!r} shows {shown.get(field)!r}")

    def rules(path, field, rest):
        def plain(rule):
            return rule and (rule["scope"], sorted(rule.get("statuses", [])))

        for rule in RULES:
            version = ask("GET", path, ROBO).headers.get("etag")
            done("PUT", path, rest | {field: rule}, who=ROBO, if_match=version)
            shown = done("GET", path, who=ROBO)
            if field not in shown or plain(shown[field]) != plain(rule):
                problems.append(f"PUT {path} with {rule} shows {shown}")
        for statuses in ([], ["completed", "completed"]):
            version = ask("GET", path, ROBO).headers.get("etag")
            done("PUT", path, rest | {field: {"scope": "specific_statuses", "statuses": statuses}}, 422, ROBO, if_match=version)

    watched = done("POST", "/todos", {"title": "Rules " + MARK, "assigned_to": FAY["id"]}, 201, ROBO)
    rules(f"/todos/{watched['id']}/notification-subscription", "subscription", {})
    rules("/notification-settings", "todo_list_subscription", {"webhook_url": "https://hook.test/robo"})

    # Every action, role and progress mode of a board.
    below = "/boards/" + done("POST", "/boards", {"name": "Below " + MARK, "parent_id": board})["id"]

    def act(**body):
        done("PATCH", below, {"revision": done("GET", below)["revision"], **body})
        return done("GET", below)

    if act(action="settings", name="Renamed " + MARK)["name"] != "Renamed " + MARK:
        problems.append("a board kept its old name")
    for mode in ("time", "hidden", "count"):
        if act(action="settings", progress_mode=mode)["progress_mode"] != mode:
            problems.append(f"a board does not show the progress mode {mode}")
    for subject, key in ((GUS["id"], GUS["uuid"]), (TEAM, TEAM)):
        for role in ("member", "admin"):
            members = {one["subject"]: one["role"] for one in act(action="invite", subject=subject, role=role)["members"]}
            if members.get(key) != role:
                problems.append(f"{subject} should be {role}: {members}")
        if any(one["subject"] == key for one in act(action="remove", subject=key)["members"]):
            problems.append(f"{subject} is still on the board")

    def category(name):
        found = [one["id"] for one in done("GET", below)["categories"] if one["name"] == name]
        if len(found) != 1:
            problems.append(f"the category {name} is on the board {len(found)} times")
        return found[0]

    act(action="category_add", name="Old")
    # Every field that a new project, task and todo can have.
    common = {"description": "More " + MARK, "ideal_minutes": 30, "progress": 50}
    files = ["https://files.test/one.png", "https://files.test/two.png?size=3"]
    inner = common | {"title": "Inner " + MARK, "status": "in_progress", "assigned_to": GUS["id"]}
    seeds = [common | {"title": "Outer " + MARK, "status": "blocked", "assigned_team": TEAM, "subtasks": [inner]}]
    project = done("POST", "/projects", {
        "name": "Full " + MARK, "description": "More " + MARK, "attachments": files, "private": False, "tasks": seeds,
        "silicon_ids": [ROBO["id"]], "carbon_ids": [GUS["id"]], "team_ids": [TEAM], "categories": ["Old"],
        "board_id": below.removeprefix("/boards/")}, 201)["id"]
    todo = done("POST", "/todos", common | {
        "title": "Full " + MARK, "assigned_to": GUS["id"], "status": "blocked", "attachments": files, "project_ids": [project],
        "categories": ["Old"], "board_id": below.removeprefix("/boards/")}, 201)["id"]
    act(action="category_edit", category_id=category("Old"), name="New")
    for path in (f"/todos/{todo}", f"/projects/{project}"):
        if done("GET", path).get("categories") != ["New"]:
            problems.append(f"GET {path} does not show the new name of its category")
    act(action="category_delete", category_id=category("New"))
    for path in (f"/todos/{todo}", f"/projects/{project}"):
        if done("GET", path).get("categories") != []:
            problems.append(f"GET {path} still shows a deleted category")

    # Every status, everywhere.
    statuses = ("in_progress", "blocked", "canceled", "yet_to_do", "completed")
    for status in statuses:
        change(f"/todos/{todo}", {"status": status})
        done("GET", f"/todos?view=all&status={status}")
    change(f"/todos/{todo}", {"ideal_minutes": 45, "progress": None, "description": None, "title": "Changed " + MARK})
    change(f"/todos/{todo}", {"attachments": files[:1]})
    change(f"/todos/{todo}", {"attachments": []})
    done("PATCH", f"/todos/{todo}", {"assigned_to": FAY["id"]})
    for status in ("in_progress", "blocked", "canceled", "yet_to_start"):
        change(f"/projects/{project}", {"status": status})
    change(f"/projects/{project}", {"private": True, "description": "Changed " + MARK, "attachments": files[:1]})
    done("PATCH", f"/projects/{project}", {"carbon_ids": []}, 422)  # its owner stays in it
    everybody = {"silicon_ids": [ROBO["id"]], "carbon_ids": [FAY["id"], GUS["id"]]}
    for people in ({"silicon_ids": []}, {"carbon_ids": [FAY["id"]]}, {"team_ids": []}, everybody):
        done("PATCH", f"/projects/{project}", people)
    task = f"/projects/{project}/tasks/" + done("POST", f"/projects/{project}/tasks", inner, 201)["id"]
    done("POST", f"/projects/{project}/tasks", common | {"title": "Child " + MARK, "parent_task_id": task.rsplit("/", 1)[1],
                                                         "assigned_team": TEAM}, 201)
    for status in statuses:
        done("PATCH", task, {"status": status})
    for body in ({"assigned_team": TEAM}, {"assigned_to": GUS["id"]}, {"assigned_to": None}, {"ideal_minutes": None, "progress": 10}):
        done("PATCH", task, body)
    for status in ("open", "resolved"):
        done("POST", f"/projects/{project}/blockers", {"title": "Entry", "description": MARK, "status": status}, 201)
    for remove in (False, True):
        done("PUT", "/project-links", {"todo_ids": [watched["id"]], "project_ids": [project], "remove": remove}, who=FAY)
        linked = done("GET", f"/todos/{watched['id']}").get("project_ids", [])
        if (project in linked) == remove:
            problems.append(f"PUT /project-links with remove = {remove} leaves {linked}")

    # Every filter of the lists.
    for view in ("assigned_to_me", "delegated_by_me", "all"):
        done("GET", f"/todos?view={view}")
    for value in ("kind=project", "kind=todo", "kind=task", "mine=true", "status=open", "status=active", "status=completed",
                  "status=blocked", "status=canceled"):
        done("GET", "/work?" + value)


def proofs():
    """Another app acts for Fay: only where it may, and only with a proof that Silicon Accounts confirms."""
    proof = "Proof sap_" + FAY["uuid"]
    check("a proof for reading todos", ask("GET", "/todos", None, authorization=proof), 200, secret=False)
    check("a proof for something it is not for", ask("GET", "/projects", None, authorization=proof), (401, 403))
    check("a proof nobody issued", ask("GET", "/todos", None, authorization="Proof sap_nobody"), 401)
    check("a proof where only a sign-in counts", ask("GET", "/people", None, authorization=proof), (401, 403))


def accounts_webhook():
    covered.add("POST /webhook/")
    check("Jun signs in", ask("GET", "/me", JUN), 200)
    time.sleep(1.1)  # an event that is older than what Commit knows about Jun changes nothing, and it counts whole seconds
    renamed = accounts_event("account.id_changed", JUN, membership_id="commit:" + JUN["uuid"], kind="carbon",
                             old_id=JUN["id"], new_id="c:juniper")
    check("/webhook/ with a wrong signature", webhook(1, renamed, secret="whsec_wrong"), 401)
    check("/webhook/ with an old signature", webhook(1, renamed, sent_at=time.time() - 900), 401)
    check("/webhook/ without a signature", send("commit-pods-api-1", "POST", "/webhook/", {}, b"{}"), 401)
    check("/webhook/ with a body that is no event", webhook(1, {"hello": "world"}), 400)
    if ask("GET", "/me", JUN).body["id"] != JUN["id"]:
        problems.append("a refused webhook changed an account")
    for copy, applied in ((1, True), (2, False)):
        reply = webhook(copy, renamed)
        check("/webhook/ with a right signature", reply, 200)
        if reply.body.get("applied") is not applied:
            problems.append(f"the same event, sent to copy {copy}: {reply}")
    if ask("GET", "/me", JUN).body["id"] != "c:juniper":
        problems.append("the new id did not arrive")


def edges():
    """What every call shares: health, unknown addresses, wrong methods, broken and too large bodies."""
    for path, status in (("/healthz", 200), ("/readyz", 200), ("/openapi.yaml", 200), ("/interface", 200), ("/nothing", 404)):
        check(path, send("commit-pods-api-1", "GET", path, {}), status)
    check("an unknown call", ask("GET", "/nothing", FAY), 404)
    check("a wrong method", ask("DELETE", "/todos", FAY), 405)
    sign_in = {"content-type": "application/json", "idempotency-key": uuid.uuid4().hex,
               "authorization": "Bearer " + TOKENS[FAY["uuid"]]}
    check("a broken body", send("commit-pods-api-1", "POST", "/api/v1/todos", sign_in, b"{"), 400)
    # One byte more than the limit, so that everything is sent before the answer comes.
    check("a too large body", send("commit-pods-api-1", "POST", "/api/v1/todos", sign_in, b" " * (1024 * 1024 + 1)), 413)


def deliveries():
    """The worker sends what the calls above caused, and nothing is left."""
    before = len(calls("webhook"))
    watched = ask("POST", "/todos", ROBO, {"title": "Heard " + MARK, "assigned_to": FAY["id"]}).body
    for status in ("in_progress", "completed"):
        check(f"a Silicon hears about {status}", ask("PATCH", f"/todos/{watched['id']}", FAY, {"status": status}), 200, secret=False)
    until("the webhooks of two changes", lambda: len(calls("webhook")) >= before + 2)
    until("the emails", lambda: len(calls("email")) >= 3)
    seen = 0
    while seen != (now := len(calls("webhook")) + len(calls("email"))):  # until nothing more arrives
        seen = now
        time.sleep(3)
    for kind in ("webhook", "email"):
        keys = [key for key, _ in calls(kind)]
        print(f"   {kind}: {len(keys)} sent, {len(keys) - len(set(keys))} twice")
        if len(keys) != len(set(keys)):
            problems.append(f"some of kind {kind} were sent twice")


def answers():
    """Everything that Fay, Gus and Robo can read."""
    seen = {}

    def read(who, path):
        reply = ask("GET", path, who)
        if who is FAY:
            check(f"GET {path}", reply, 200, secret=False)
        # An error names its request, which is never the same.
        seen[f"{who['id']} {path}"] = reply.body if reply.status == 200 else reply.status
        return reply.body["items"] if reply.status == 200 and "items" in reply.body else []

    for who in (FAY, GUS, ROBO):
        for path in ("/me", "/email-settings", "/contacts/connection", "/people"):
            read(who, path)
        for board in read(who, "/boards"):
            read(who, f"/boards/{board['id']}")
            read(who, f"/work?board_id={board['id']}")
        for todo in read(who, "/todos?limit=100"):
            read(who, f"/todos/{todo['id']}")
            read(who, f"/todos/{todo['id']}/notes")
        for project in read(who, "/projects?limit=100"):
            for part in ("", "/diary", "/tasks", "/entries", "/versions"):
                read(who, f"/projects/{project['id']}{part}")
    read(ROBO, "/notification-settings")
    read(FAY, f"/silicons/{ROBO['id']}/allowed-accounts")
    return seen


def remember_answers():
    ANSWERS.write_text(json.dumps(answers()))


def same_answers():
    before, now = json.loads(ANSWERS.read_text()), answers()
    print(f"   {len(now)} answers")
    if len(now) < 20:
        problems.append("there is hardly anything to compare")
    for path in sorted(before.keys() | now.keys()):
        if before.get(path) != now.get(path):
            problems.append(f"another answer than before: {path}: {str(before.get(path))[:300]} -> {str(now.get(path))[:300]}")


def complete(document):
    known = {f"{method.upper()} {path}" for path, methods in document["paths"].items() for method in methods
             if method in ("get", "put", "post", "patch", "delete")}
    for name in sorted(known - covered):
        problems.append(f"{name} has no case in this test")
    for name in sorted(covered - known):
        problems.append(f"{name} is not in openapi.yaml")
    # The router's own list, so that a call missing in openapi.yaml is found too.
    source = pathlib.Path("/test/router.rs").read_text().split("pub fn router(", 1)[1].split("async fn not_found", 1)[0]
    outside, routes = {"GET /healthz", "GET /readyz"}, 0
    for path, handlers in re.findall(r'\.route\(\s*"([^"]+)",(.*?)(?=\.route\(|\.layer\(|\.merge\()', source, re.S):
        for method in re.findall(r"\b(get|put|post|patch|delete)\(", handlers):
            routes += 1
            if f"{method.upper()} {path}" not in known | outside:
                problems.append(f"{method.upper()} {path} is in the router but not in openapi.yaml")
    if not known or not routes or not covered:
        problems.append(f"nothing was tested: {len(known)} calls in openapi.yaml, {routes} in the router, {len(covered)} made")
    return len(known)


def finish(what):
    print(f"   {what}, {checks['checks']} checks, {len(problems)} problems")
    for problem in problems:
        print("   - " + problem)
    sys.exit(bool(problems))


if __name__ == "__main__":
    if len(sys.argv) > 1:
        globals()[sys.argv[1]]()
        finish(sys.argv[1])
    document = yaml.safe_load(send("commit-pods-api-1", "GET", "/openapi.yaml", {}).raw)
    names = [f"{method.upper()} {path}" for path, methods in document["paths"].items() for method in methods]
    verbs = {"list": "", "create": "", "read": "", "update": "", "delete": ""}
    for name in names:
        method, path = name.split(" ")
        if path.startswith("/obo/"):
            *parts, verb = path.removeprefix("/obo").split("/")
            assert verb in verbs, name
            OLD_NAMES[f"{method} {'/'.join(parts)}"] = name
    steps = [("calls without a sign-in", without_sign_in), ("account, contacts and people", account_and_people),
             ("notification settings", lambda: [notifications(old) for old in (False, True)])]
    board = None

    def product(old):
        global board
        board = board or boards()
        todos(board, old)
        projects(board, old)

    steps += [("boards, todos and projects", lambda: product(False)), ("the same with the older names", lambda: product(True)),
              ("every value to choose from", lambda: choices(board)), ("proofs of other apps", proofs),
              ("messages from Silicon Accounts", accounts_webhook), ("edges", edges), ("webhooks and emails", deliveries)]
    for title, step in steps:
        print("   " + title)
        try:
            step()
        except Exception as error:
            problems.append(f"{title} ended early: {error!r}")
    finish(f"{complete(document)} calls")
