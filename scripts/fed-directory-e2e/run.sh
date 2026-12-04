#!/usr/bin/env bash
# Harness e2e «entra da una directory»: tre server usa e getta in una rete docker isolata, mai server reali.
#   A  a.test  Tuwunel, home del client di prova (bob)         http://127.0.0.1:18448
#   B  b.test  Tuwunel, ospita le stanze pubbliche (alice)
#   C  c.test  directory finta (fake_directory.py): solo GET publicRooms, non è nella stanza, make_join → 403
# Federazione su TLS autofirmato (8448), nomi risolti dagli alias della rete docker; la porta 8008 serve il client.
#   ./run.sh up      avvia, crea utenti e stanze, scrive out/config.json
#   ./run.sh test    up + cargo test (--ignored) + down (anche in caso di errore); ripetibile, volumi sempre freschi
#   ./run.sh down    distrugge container, rete e out/
# Richiede docker; le immagini (tuwunel, python:3-alpine) si scaricano alla prima volta. Stesso comando in CI.
set -euo pipefail
cd "$(dirname "$0")"
NET=gnobbi-fedjoin
TUW=ghcr.io/matrix-construct/tuwunel:latest
PY=python:3-alpine
OUT=$PWD/out
ROOMS=(fedjoin-first:10 fedjoin-fallback fedjoin-nodir:10 fedjoin-v12) # the fallback and v12 rooms have opaque IDs

down() {
  docker rm -fv $NET-client $NET-a $NET-b $NET-c >/dev/null 2>&1 || true
  docker network rm $NET >/dev/null 2>&1 || true
  rm -rf "$OUT"
}

tuwunel() { # tuwunel <nome> <server_name>
  local name=$1 sn=$2
  cat > "$OUT/$name.toml" <<T
[global]
server_name = "$sn"
database_path = "/var/lib/tuwunel"
allow_registration = true
yes_i_am_very_very_sure_i_want_an_open_registration_server_prone_to_abuse = true
new_user_displayname_suffix = ""
[global.http.listen]
address = ["0.0.0.0"]
port = [8008, 8448]
[global.tls]
certs = "/certs/cert.pem"
key = "/certs/key.pem"
dual_protocol = true
[global.network.http]
ip_range_denylist = []
allow_invalid_tls_certificates = true
[global.federation.keys]
trusted_servers = []
T
  docker run -d --name $NET-$name --network $NET --network-alias "$sn" \
    -v "$OUT/$name.toml:/etc/tuwunel.toml:ro" -v "$OUT/certs:/certs:ro" -e TUWUNEL_CONFIG=/etc/tuwunel.toml $TUW >/dev/null
}

wait_up() { # wait_up <url>
  for _ in $(seq 60); do curl -q --noproxy '*' -fsS "$1/_matrix/client/versions" >/dev/null 2>&1 && return 0; sleep 0.5; done
  echo "timeout in attesa di $1" >&2; return 1
}

jq_() { python3 -c "import sys,json;print(json.load(sys.stdin)$1)"; }

register() { # register <url> <user> → access token
  curl -q --noproxy '*' -fsS -X POST "$1/_matrix/client/v3/register" -H 'Content-Type: application/json' \
    -d "{\"username\":\"$2\",\"password\":\"pw-$2-fedjoin\",\"auth\":{\"type\":\"m.login.dummy\"},\"inhibit_login\":false}" | jq_ "['access_token']"
}

up() {
  down; mkdir -p "$OUT/certs"
  openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=fedjoin -keyout "$OUT/certs/key.pem" -out "$OUT/certs/cert.pem" \
    -addext "subjectAltName=DNS:a.test,DNS:b.test,DNS:c.test" 2>/dev/null
  chmod 644 "$OUT/certs/key.pem" # solo chiave di prova, vive 2 giorni in out/ (non versionato)
  docker network create --internal $NET >/dev/null
  tuwunel b b.test; tuwunel a a.test
  # Only the fixed client relay is published; A/B/C have no route out of the federation network.
  docker run -d --name $NET-client --network bridge -p 127.0.0.1:18448:8008 \
    -v "$PWD:/app:ro" $PY python3 /app/client_proxy.py >/dev/null
  docker network connect "$NET" "$NET-client"
  wait_up http://127.0.0.1:18448
  local bt; bt=$(register http://127.0.0.1:18448 bob)
  # B non ha porta host: alice e le stanze si creano da un container sulla stessa rete.
  ids=(); while IFS= read -r l; do ids+=("$l"); done < <(docker run --rm --network $NET -v "$PWD:/app:ro" $PY python3 /app/b_setup.py "${ROOMS[@]}")
  [ "${#ids[@]}" -eq "${#ROOMS[@]}" ] || { echo "stanze su B non create" >&2; return 1; }
  python3 - "$OUT" "${ids[@]}" <<P
import json,sys
out,*ids=sys.argv[1:]
names=["fedjoin-first","fedjoin-fallback","fedjoin-nodir","fedjoin-v12"]
aliases={"fedjoin-fallback":"#fedjoin-fallback:c.test","fedjoin-v12":"#fedjoin-v12:b.test"}
json.dump([{"room_id":i,"name":n,"canonical_alias":aliases.get(n),"num_joined_members":1,"world_readable":False,"guest_can_join":False,"join_rule":"public"} for i,n in zip(ids,names)],open(out+"/rooms.json","w"))
json.dump({"url":"http://127.0.0.1:18448","bob_mxid":"@bob:a.test","bob_password":"pw-bob-fedjoin","directory":"c.test","room_server":"b.test",
 "c_log":out+"/c.log","rooms":{n:i for i,n in zip(ids,names)}},open(out+"/config.json","w"),indent=1)
P
  : > "$OUT/c.log"; chmod 666 "$OUT/c.log"
  docker run -d --name $NET-c --network $NET --network-alias c.test -v "$PWD:/app:ro" -v "$OUT:/out" -v "$OUT/certs:/certs:ro" \
    $PY python3 /app/fake_directory.py /out/rooms.json /out/c.log /certs/cert.pem /certs/key.pem >/dev/null
  for _ in $(seq 40); do docker run --rm --network $NET --entrypoint "" $PY python3 -c "import urllib.request as u,ssl;u.urlopen('https://c.test:8448/_matrix/federation/v1/publicRooms',context=ssl._create_unverified_context())" 2>/dev/null && break; sleep 0.5; done
  : > "$OUT/c.log" # le sonde di attesa non contano
  echo "pronto: $OUT/config.json"
}

case "${1:-test}" in
  up) up ;;
  down) down ;;
  test)
    trap down EXIT; up
    (cd ../.. && FED_JOIN_CONFIG="$OUT/config.json" cargo test --locked -p matrix-engine --features sdk --test fed_directory_join -- --ignored --test-threads=1 --nocapture) ;;
  *) echo "uso: $0 up|test|down" >&2; exit 2 ;;
esac
