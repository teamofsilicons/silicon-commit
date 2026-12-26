"""Stand-in for everything Commit calls, for deploy/pods/two-copies.sh only: Silicon Accounts, Silicon Organizations,
Postmark and a Silicon's webhook. Everything in it is made up, and it is never part of the image.

`python3 stand_in.py` makes the certificates and the signing key, then serves https://*.test on port 443.
"""
import base64
import http.server
import json
import pathlib
import ssl
import subprocess
import threading
import time
import uuid

SHARED = pathlib.Path("/shared")  # a volume: the copies read the certificates from it
PRIVATE = pathlib.Path("/tmp/stand-in")
ISSUER = "https://accounts.test"
SLOW = 7  # seconds Silicon Organizations needs for Dora


def account(name, kind="carbon", custodian=None):
    prefix = "c" if kind == "carbon" else "si"
    return {"uuid": str(uuid.uuid5(uuid.NAMESPACE_DNS, name + ".test")), "id": f"{prefix}:{name}", "kind": kind,
            "custodian": custodian and {key: custodian[key] for key in ("uuid", "id", "kind")}}


ADA, BEA, CLEO, DORA, ELI = (account(name) for name in ("ada", "bea", "cleo", "dora", "eli"))
SCOUT = account("scout", "silicon", ADA)
ACCOUNTS = [ADA, BEA, CLEO, DORA, ELI, SCOUT]


def openssl(*arguments, **options):
    return subprocess.run(["openssl", *arguments], check=True, capture_output=True, **options).stdout


def certificate(name, hosts):
    """A throwaway authority SHARED/<name>-ca.pem and a certificate it signed for `hosts`."""
    curve = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes"]
    ca, key, request = SHARED / f"{name}-ca.pem", PRIVATE / f"{name}-ca.key", PRIVATE / f"{name}.csr"
    openssl("req", "-x509", *curve, "-days", "2", "-subj", f"/CN=commit-pods {name}", "-keyout", key, "-out", ca)
    openssl("req", "-new", *curve, "-subj", f"/CN={hosts[0]}", "-keyout", SHARED / f"{name}.key", "-out", request)
    names = ",".join("DNS:" + host for host in hosts)
    (PRIVATE / "ext").write_text(f"basicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\nsubjectAltName={names}\n")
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
    payload = headers["authorization"].split(".")[1]
    uid = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))["sub"]
    return next(who for who in ACCOUNTS if who["uuid"] == uid)


CALLS = []  # what was sent to Postmark and to the Silicon's webhook: kind, key, sender's address
DELAY = {"email": 0.1, "webhook": 0.2}
LOCK = threading.Lock()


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
        reply = self.reply(self.headers["host"].split(":")[0], self.path, body)
        data = json.dumps(reply or {"error": {"code": "account_not_found", "message": "Unknown."}}).encode()
        self.send_response(200 if reply else 404)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def record(self, kind, key):
        with LOCK:
            CALLS.append([kind, key, self.client_address[0]])
        time.sleep(DELAY[kind])
        return {"ErrorCode": 0}

    def reply(self, host, path, body):
        if path == "/test/calls":
            return {"calls": CALLS}
        if path == "/test/delay":
            DELAY.update(json.loads(body))
            return DELAY
        if host == "mail.test":
            return self.record("email", json.loads(body)["Metadata"]["commit_job_id"])
        if host == "hook.test":
            return self.record("webhook", self.headers["idempotency-key"])
        if host == "organizations.test":
            who = subject(self.headers)
            time.sleep(SLOW if who is DORA else 0)
            return {"account_uuid": who["uuid"], "groups": [], "share_targets": [], "organizations": []}
        if path == "/.well-known/openid-configuration":
            return {"issuer": ISSUER, "authorization_endpoint": ISSUER + "/authorize",
                    "token_endpoint": ISSUER + "/v1/oauth/token", "jwks_uri": ISSUER + "/.well-known/jwks.json"}
        if path == "/.well-known/jwks.json":
            public = openssl("pkey", "-in", PRIVATE / "token.key", "-pubout", "-outform", "DER")[-32:]
            return {"keys": [{"kty": "OKP", "crv": "Ed25519", "kid": "k1", "use": "sig", "alg": "EdDSA", "x": b64(public)}]}
        # It never says that a sign-in ended: a copy has to know that from Accounts' webhook alone.
        if path == "/v1/oauth/introspect":
            return {"active": True, "client_id": "commit", "token_type": "access_token"}
        if path == "/v1/proofs/verify":
            who = next(who for who in ACCOUNTS if "sap_" + who["uuid"] in body.decode())
            expires = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 300))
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
            if path.replace("%3A", ":") in ("/v1/accounts/" + who["uuid"], "/v1/accounts/by-id/" + who["id"]):
                return {**who, "display_name": who["id"], "pfp_url": "", "status": "active"}
        return None


class Server(http.server.ThreadingHTTPServer):
    request_queue_size = 128


if __name__ == "__main__":
    PRIVATE.mkdir()
    openssl("genpkey", "-algorithm", "ed25519", "-out", PRIVATE / "token.key")
    certificate("db", ["db.test"])
    certificate("web", ["accounts.test", "organizations.test", "contacts.test", "mail.test", "hook.test"])
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(SHARED / "web.crt", SHARED / "web.key")
    server = Server(("", 443), StandIn)
    server.socket = tls.wrap_socket(server.socket, server_side=True, do_handshake_on_connect=False)
    (SHARED / "ready").touch()
    server.serve_forever()
