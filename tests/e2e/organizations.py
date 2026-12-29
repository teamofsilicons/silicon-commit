"""Loopback stand-in for the website suite: its accounts have no teams."""
import base64
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json


class Organizations(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != '/v1/integrations/commit/me':
            self.send_error(404)
            return
        # Commit has already checked this token with the local Accounts stack.
        payload = self.headers['Authorization'].split('.')[1]
        account = json.loads(base64.urlsafe_b64decode(payload + '=' * (-len(payload) % 4)))['sub']
        body = json.dumps({'account_uuid': account, 'groups': [], 'share_targets': [], 'organizations': []}).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)


if __name__ == '__main__':
    ThreadingHTTPServer(('127.0.0.1', 4142), Organizations).serve_forever()
