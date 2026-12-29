"""Stand-in for everything Commit calls, for the tests in deploy/pods/ only: Silicon Accounts, Silicon Organizations,
Silicon Contacts, Postmark and a Silicon's webhook. Everything in it is made up, and it is never part of the image.

`python3 stand_in.py` makes the certificates and the signing key, then serves https://*.test on port 443.
"""
import base64
import collections
import http.server
import json
import pathlib
import ssl
import subprocess
import threading
import time
import urllib.parse
import uuid

SHARED = pathlib.Path("/shared")  # a volume: the copies read the certificate for our other services from it
PRIVATE = pathlib.Path("/tmp/stand-in")
ISSUER = "https://accounts.test"
SLOW = 7  # seconds Silicon Organizations needs for Dora


def account(name, kind="carbon", custodian=None):
    prefix = "c" if kind == "carbon" else "si"
    return {"uuid": str(uuid.uuid5(uuid.NAMESPACE_DNS, name + ".test")), "id": f"{prefix}:{name}", "kind": kind,
            "custodian": custodian and {key: custodian[key] for key in ("uuid", "id", "kind")}}


ADA, BEA, CLEO, DORA, ELI = (account(name) for name in ("ada", "bea", "cleo", "dora", "eli"))
SCOUT = account("scout", "silicon", ADA)
# For the test of every call: Fay owns everything, Gus works with her, Hal is a stranger, Jun gets a new id.
FAY, GUS, HAL, JUN = (account(name) for name in ("fay", "gus", "hal", "jun"))
ROBO = account("robo", "silicon", FAY)
ACCOUNTS = [ADA, BEA, CLEO, DORA, ELI, SCOUT, FAY, GUS, HAL, JUN, ROBO]
TEAM = "team:acme/crew"  # only Fay is in it
PHOTO = str(uuid.uuid5(uuid.NAMESPACE_DNS, "photo.test"))


def openssl(*arguments, **options):
    return subprocess.run(["openssl", *arguments], check=True, capture_output=True, **options).stdout


def certificate(name, hosts):
    """A throwaway authority SHARED/<name>-ca.pem and a certificate it signed for `hosts`."""
    curve = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes"]
    ca, key, request = SHARED / f"{name}-ca.pem", PRIVATE / f"{name}-ca.key", PRIVATE / f"{name}.csr"
    openssl("req", "-x509", *curve, "-days", "2", "-subj", f"/CN=commit-pods {name}",
            "-addext", "keyUsage=critical,keyCertSign,cRLSign", "-keyout", key, "-out", ca)
    openssl("req", "-new", *curve, "-subj", f"/CN={hosts[0]}", "-keyout", SHARED / f"{name}.key", "-out", request)
    names = ",".join("DNS:" + host for host in hosts)
    (PRIVATE / "ext").write_text("basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n"
                                "subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid\n" + f"subjectAltName={names}\n")
    openssl("x509", "-req", "-in", request, "-CA", ca, "-CAkey", key, "-CAcreateserial", "-days", "2",
            "-extfile", PRIVATE / "ext", "-out", SHARED / f"{name}.crt")
    (SHARED / f"{name}.key").chmod(0o600)


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def token(who, issued_ago=60):
    """An access token as Silicon Accounts signs them."""
    now = int(time.time())
    claims = {"iss": ISSUER, "sub": who["uuid"], "aud": "commit", "iat": now - issued_ago, "exp": now + 1800,
              "kind": who["kind"], "id": who["id"], "mid": "commit:" + who["uuid"], "fid": "fam-" + who["uuid"],
              "scope": "profile email"}
    text = b64(b'{"alg":"EdDSA","typ":"JWT","kid":"k1"}') + "." + b64(json.dumps(claims).encode())
    message = PRIVATE / uuid.uuid4().hex
    message.write_text(text)
    return text + "." + b64(openssl("pkeyutl", "-sign", "-inkey", PRIVATE / "token.key", "-rawin", "-in", message))


def subject(headers):
    if headers["authorization"].startswith("Proof sap_"):
        return next(who for who in ACCOUNTS if who["uuid"] in headers["authorization"])
    payload = headers["authorization"].split(".")[1]
    uid = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))["sub"]
    return next(who for who in ACCOUNTS if who["uuid"] == uid)


CALLS = []  # what was sent to Postmark and to the Silicon's webhook: kind, key, sender's address
ASKED = collections.Counter()  # how often Commit asked, by host and path
DELAY = {"email": 0.1, "webhook": 0.2, "check": 0}  # check: is this sign-in still good, and which teams is it in
BUSY = {"webhook": 0}  # how many webhooks the Silicon still refuses
LOCK = threading.Lock()
CONTACTS = {}  # Silicon Contacts: what each account saved about others


def profile(who):
    return {**who, "display_name": who["id"], "pfp_url": "", "status": "active"}


def contacts(headers, method, path, query, body):
    saved = CONTACTS.setdefault(subject(headers)["uuid"], {})
    if path == "/v1/me":
        return profile(subject(headers))
    if path == "/v1/relationships":
        return {"items": [{"uuid": uid, "blocked": False} for uid in saved]}
    if path == "/v1/lookup":
        return next((profile(who) for who in ACCOUNTS if query["q"][0] in (who["uuid"], who["id"])), None)
    if path == "/v1/contacts" and method == "POST":
        contact = json.loads(body)
        who = next(who for who in ACCOUNTS if who["uuid"] == contact["id"])
        saved[who["uuid"]] = {**contact, "uuid": who["uuid"], "account": profile(who), "photo_id": PHOTO, "blocked": False}
        return saved[who["uuid"]]
    if path == "/v1/contacts":
        offset = int(query.get("offset", ["0"])[0])
        return {"items": list(saved.values())[offset:], "total": len(saved)}
    if path.startswith("/v1/photos/"):
        return {"picture": path}
    return saved.get(path.removeprefix("/v1/contacts/"))


class StandIn(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        self.answer()

    def do_POST(self):
        self.answer()

    def log_message(self, *_):
        pass

    def answer(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0))
        address = urllib.parse.urlsplit(self.path)
        host = self.headers["host"].split(":")[0]
        with LOCK:
            ASKED[f"{host}{address.path}"] += 1
        if host == "contacts.test":
            reply = contacts(self.headers, self.command, address.path, urllib.parse.parse_qs(address.query), body)
        else:
            reply = self.reply(host, urllib.parse.unquote(address.path), body)
        data = json.dumps(reply or {"error": {"code": "account_not_found", "message": "Unknown."}}).encode()
        self.send_response(503 if reply == BUSY else 200 if reply else 404)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def record(self, kind, key):
        with LOCK:
            CALLS.append([kind, key, self.client_address[0]])
            if kind == "webhook" and BUSY["webhook"]:
                BUSY["webhook"] -= 1
                return BUSY
        time.sleep(DELAY[kind])
        return {"ErrorCode": 0}

    def reply(self, host, path, body):
        if path == "/test/calls":
            return {"calls": CALLS, "asked": ASKED}
        if path == "/test/busy":
            BUSY.update(json.loads(body))
            return {"ok": True}
        if path == "/test/delay":
            DELAY.update(json.loads(body))
            return DELAY
        if host == "mail.test":
            return self.record("email", json.loads(body)["Metadata"]["commit_job_id"])
        if host == "hook.test":
            return self.record("webhook", self.headers["idempotency-key"])
        if host == "organizations.test":
            who = subject(self.headers)
            time.sleep(SLOW if who is DORA else DELAY["check"])
            if who is not FAY:
                return {"account_uuid": who["uuid"], "groups": [], "share_targets": [], "organizations": []}
            return {"account_uuid": who["uuid"], "groups": [TEAM], "organizations": [],
                    "share_targets": [{"type": "team", "id": TEAM.removeprefix("team:"), "name": "Crew", "org_id": "acme"}]}
        if path == "/.well-known/openid-configuration":
            return {"issuer": ISSUER, "authorization_endpoint": ISSUER + "/authorize",
                    "token_endpoint": ISSUER + "/v1/oauth/token", "jwks_uri": ISSUER + "/.well-known/jwks.json"}
        if path == "/.well-known/jwks.json":
            public = openssl("pkey", "-in", PRIVATE / "token.key", "-pubout", "-outform", "DER")[-32:]
            return {"keys": [{"kty": "OKP", "crv": "Ed25519", "kid": "k1", "use": "sig", "alg": "EdDSA", "x": b64(public)}]}
        # It never says that a sign-in ended: a copy has to know that from Accounts' webhook alone.
        if path == "/v1/oauth/introspect":
            time.sleep(DELAY["check"])
            payload = urllib.parse.parse_qs(body.decode())["token"][0].split(".")[1]
            claims = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))
            return {**claims, "active": True, "client_id": "commit", "token_type": "access_token"}
        expires = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 300))
        if path == "/v1/proofs/user-verification":
            token_of = {"authorization": "Bearer " + json.loads(body)["subject_token"]}
            return {"proof_id": "prf_contacts", "kind": "user_verification", "expires_at": expires,
                    "proof_token": "sap_" + subject(token_of)["uuid"]}
        if path == "/v1/proofs/verify":
            who = next((who for who in ACCOUNTS if "sap_" + who["uuid"] in body.decode()), None)
            if not who:
                return {"valid": False, "expires_at": None}
            return {"valid": True, "proof_id": "prf_" + who["uuid"], "kind": "user_verification", "expires_at": expires,
                    "issuing_app": {"app_id": "interface", "name": "interface"},
                    "receiving_app": {"app_id": "commit", "name": "commit"},
                    "user": {key: who[key] for key in ("uuid", "id", "kind")}, "scopes": ["commit.todos.list"]}
        if path == "/v1/userinfo":
            who = subject(self.headers)
            view = {**who, "membership_id": "commit:" + who["uuid"], "display_name": who["id"], "pfp_url": "", "version": 1}
            if who["kind"] == "carbon":
                view |= {"email": who["id"][2:] + "@example.test", "email_verified": True}
            return view
        for who in ACCOUNTS:
            if path in ("/v1/accounts/" + who["uuid"], "/v1/accounts/by-id/" + who["id"]):
                return profile(who)
        return None


class Server(http.server.ThreadingHTTPServer):
    request_queue_size = 128


if __name__ == "__main__":
    PRIVATE.mkdir()
    openssl("genpkey", "-algorithm", "ed25519", "-out", PRIVATE / "token.key")
    certificate("db", ["db.test"])
    # Every pod has the certificates of its database's authority in this file.
    pathlib.Path("/certificates/rds.pem").write_bytes((SHARED / "db-ca.pem").read_bytes())
    certificate("web", ["accounts.test", "organizations.test", "contacts.test", "mail.test", "hook.test"])
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(SHARED / "web.crt", SHARED / "web.key")
    server = Server(("", 443), StandIn)
    server.socket = tls.wrap_socket(server.socket, server_side=True, do_handshake_on_connect=False)
    (SHARED / "ready").touch()
    server.serve_forever()
