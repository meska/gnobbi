#!/usr/bin/env python3
"""Server C: a directory server like MRS (etkecc/mrs): only /_matrix/federation/v1/publicRooms (GET; POST too, because
Tuwunel relays a client's /publicRooms as a federation POST; the filter is ignored: it lists everything).
It lists rooms that live on another server and is NOT a member: make_join & co. answer 403.
Every request is appended to LOG as one JSON line {"method","path"} (the test counts the join attempts).
Usage: fake_directory.py ROOMS_JSON LOG CERT KEY   (HTTPS on :8448)"""
import json, ssl, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

rooms_file, log_file, cert, key = sys.argv[1:5]


class H(BaseHTTPRequestHandler):
    def reply(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def handle_any(self):
        with open(log_file, "a") as f:
            f.write(json.dumps({"method": self.command, "path": self.path}) + "\n")
        n = int(self.headers.get("Content-Length") or 0)
        n and self.rfile.read(n)
        if self.command in ("GET", "POST") and self.path.split("?")[0] == "/_matrix/federation/v1/publicRooms":
            chunk = json.load(open(rooms_file))
            return self.reply(200, {"chunk": chunk, "total_room_count_estimate": len(chunk)})
        if "/make_join/" in self.path or "/send_join/" in self.path or "/make_knock/" in self.path:
            return self.reply(403, {"errcode": "M_FORBIDDEN", "error": "not in the room"})
        self.reply(404, {"errcode": "M_UNRECOGNIZED", "error": "Unrecognized request"})

    do_GET = do_POST = do_PUT = handle_any

    def log_message(self, *_):
        pass


bind = (sys.argv[5], int(sys.argv[6])) if len(sys.argv) > 5 else ("0.0.0.0", 8448)
srv = ThreadingHTTPServer(bind, H)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(cert, key)
srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
srv.serve_forever()
