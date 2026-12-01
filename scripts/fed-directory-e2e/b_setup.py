#!/usr/bin/env python3
"""Runs in the docker network: waits for B, registers alice, creates one public room per name, prints the room IDs (one per line)."""
import json, sys, time, urllib.request as u

B = "http://b.test:8008"


def post(path, body, token=None):
    h = {"Content-Type": "application/json", **({"Authorization": "Bearer " + token} if token else {})}
    return json.load(u.urlopen(u.Request(B + path, json.dumps(body).encode(), h)))


for _ in range(120):
    try:
        u.urlopen(B + "/_matrix/client/versions")
        break
    except OSError:
        time.sleep(0.5)
token = post("/_matrix/client/v3/register", {"username": "alice", "password": "pw-alice-fedjoin", "auth": {"type": "m.login.dummy"}})["access_token"]
for arg in sys.argv[1:]:
    name, _, version = arg.partition(":")  # name[:room_version]; v12 room IDs carry no server name
    print(post("/_matrix/client/v3/createRoom", {**({"room_version": version} if version else {}), "name": name, "room_alias_name": name, "visibility": "public", "preset": "public_chat"}, token)["room_id"])
