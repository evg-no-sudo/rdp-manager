#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
fixture=$(mktemp -d /tmp/rdp-manager-native.XXXXXXXX)
server_pid=
cleanup(){ if [ -n "$server_pid" ];then kill "$server_pid" 2>/dev/null||true;wait "$server_pid" 2>/dev/null||true;fi;rm -rf "$fixture"; }
trap cleanup EXIT HUP INT TERM
openssl req -x509 -newkey rsa:2048 -nodes -keyout "$fixture/key.pem" -out "$fixture/cert.pem" -days 1 -subj '/CN=fixture.local' -addext 'subjectAltName=DNS:fixture.local,IP:127.0.0.1' > "$fixture/openssl.log" 2>&1
openssl req -x509 -newkey rsa:2048 -nodes -keyout "$fixture/changed-key.pem" -out "$fixture/changed-cert.pem" -days 1 -subj '/CN=fixture.local' -addext 'subjectAltName=DNS:fixture.local,IP:127.0.0.1' > "$fixture/changed-openssl.log" 2>&1
cc -std=gnu11 -Wno-deprecated-declarations native/fixture_server.c -o "$fixture/server" $(pkg-config --cflags --libs freerdp-server3 winpr3)
port=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
export XDG_CONFIG_HOME="$fixture/config"
export XDG_DATA_HOME="$fixture/data"
mkdir "$XDG_CONFIG_HOME" "$XDG_DATA_HOME"
cat > "$fixture/krb5.conf" <<EOF
[libdefaults]
default_realm = RDP.TEST
dns_lookup_kdc = false
dns_lookup_realm = false
EOF
export KRB5_CONFIG="$fixture/krb5.conf"
export KRB5CCNAME="FILE:$fixture/krb5cc"
export KRB5_KTNAME="FILE:$fixture/keytab"
export RDP_MANAGER_NATIVE_FIXTURE="$fixture"
export RDP_MANAGER_NATIVE_PORT="$port"
# Only opt in from a private test display. The GTK test accepts the fixture's
# self-signed certificate for this session and uses an in-memory profile store.
if [ "${RDP_MANAGER_TEST_TABS:-}" = isolated ]; then
    export RDP_MANAGER_TEST_LOGOFF="$fixture/fixture-logoff"
    export RDP_MANAGER_TEST_DROP="$fixture/fixture-drop"
    RDP_MANAGER_TEST_STRESS=1 "$fixture/server" "$port" "$fixture/cert.pem" "$fixture/key.pem" \
        "$fixture/input.log" "$fixture/ready" "$fixture/changed-cert.pem" "$fixture/changed-key.pem" >"$fixture/server.log" 2>&1 &
    server_pid=$!
    for attempt in $(seq 1 50);do if [ -f "$fixture/ready" ];then break;fi;sleep 0.1;done
    test -f "$fixture/ready"
    cargo test --locked --offline gtk_disconnect_tabs -- --ignored --nocapture
    exit 0
fi
"$fixture/server" "$port" "$fixture/cert.pem" "$fixture/key.pem" "$fixture/input.log" "$fixture/ready" "$fixture/changed-cert.pem" "$fixture/changed-key.pem" > "$fixture/server.log" 2>&1 &
server_pid=$!
for attempt in $(seq 1 50);do if [ -f "$fixture/ready" ];then break;fi;sleep 0.1;done
# Exercise the actual EGFX/GDI handlers using a connected context/cache.
cc -std=gnu11 -Wno-deprecated-declarations native/test_graphics.c -o "$fixture/test-graphics" $(pkg-config --cflags --libs freerdp-client3 winpr3)
if ! timeout 30s "$fixture/test-graphics" "$port" > "$fixture/graphics.log" 2>&1;then cat "$fixture/graphics.log" "$fixture/server.log";exit 1;fi
grep -E "^EGFX:" "$fixture/graphics.log"
kill "$server_pid" 2>/dev/null||true
wait "$server_pid" 2>/dev/null||true
rm -f "$fixture/ready"
"$fixture/server" "$port" "$fixture/cert.pem" "$fixture/key.pem" "$fixture/input.log" "$fixture/ready" "$fixture/changed-cert.pem" "$fixture/changed-key.pem" > "$fixture/server.log" 2>&1 &
server_pid=$!
for attempt in $(seq 1 50);do if [ -f "$fixture/ready" ];then break;fi;sleep 0.1;done
if ! cargo test --locked --offline rdp_live -- --ignored > "$fixture/client.log" 2>&1;then cat "$fixture/client.log" "$fixture/server.log";exit 1;fi
grep -E "test rdp::|test result:" "$fixture/client.log"
kill "$server_pid" 2>/dev/null || true
wait "$server_pid" 2>/dev/null || true
rm -f "$fixture/ready"
RDP_MANAGER_TEST_CLIPBOARD=1 "$fixture/server" "$port" "$fixture/cert.pem" "$fixture/key.pem" \
    "$fixture/clipboard-events.log" "$fixture/ready" "$fixture/changed-cert.pem" \
    "$fixture/changed-key.pem" >"$fixture/clipboard-server.log" 2>&1 &
server_pid=$!
for attempt in $(seq 1 50); do
    if [ -f "$fixture/ready" ]; then break; fi
    sleep 0.1
done
mkdir "$fixture/clipboard-config"
if ! XDG_CONFIG_HOME="$fixture/clipboard-config" timeout 12s "$fixture/test-graphics" "$port" clipboard >"$fixture/clipboard-client.log" 2>&1; then
    cat "$fixture/clipboard-client.log" "$fixture/clipboard-server.log" "$fixture/clipboard-events.log"
    exit 1
fi
grep -Fx CLIPBOARD_CLIENT_TO_SERVER_OK "$fixture/clipboard-events.log"
grep -Fx CLIPBOARD_SERVER_TO_CLIENT_OK "$fixture/clipboard-client.log"

# A separate process per synthetic desktop, all clients in one Rust process.
if [ "${RDP_STRESS:-0}" = 1 ]; then
    python3 - "$fixture" <<'PY'
import os, pathlib, socket, subprocess, sys, time
root = pathlib.Path(sys.argv[1])
peers, ports = [], []
try:
    for index in range(15):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = str(sock.getsockname()[1])
        ready = root / f"ready-{index}"
        with (root / f"peer-{index}.log").open("w") as log:
            peer = subprocess.Popen([root / "server", port, root / "cert.pem", root / "key.pem",
                root / f"input-{index}", ready, root / "changed-cert.pem", root / "changed-key.pem"],
                stdout=log, stderr=subprocess.STDOUT,
                env={**os.environ, "RDP_MANAGER_TEST_STRESS": "1"})
        peers.append(peer)
        for _ in range(200):
            if ready.exists():
                break
            time.sleep(.02)
        else:
            raise RuntimeError(f"Peer {index} did not start")
        ports.append(port)
    os.environ["RDP_TEST_PORTS"] = ",".join(ports)
    os.environ["WLOG_LEVEL"] = "OFF"
    subprocess.run(["cargo", "test", "--locked", "--offline", "concurrent_sessions",
                    "--", "--ignored", "--nocapture"], check=True, timeout=180)
finally:
    for peer in peers:
        peer.terminate()
    for peer in peers:
        peer.wait()
PY
fi
