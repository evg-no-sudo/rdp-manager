#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
fixture=$(mktemp -d /tmp/rdp-manager-native.XXXXXXXX)
server_pid=
second=
cleanup(){ if [ -n "$second" ];then kill "$second" 2>/dev/null || true;wait "$second" 2>/dev/null || true;fi; if [ -n "$server_pid" ];then kill "$server_pid" 2>/dev/null||true;wait "$server_pid" 2>/dev/null||true;fi;rm -rf "$fixture"; }
trap cleanup EXIT HUP INT TERM
openssl req -x509 -newkey rsa:2048 -nodes -keyout "$fixture/key.pem" -out "$fixture/cert.pem" -days 1 -subj '/CN=fixture.local' -addext 'subjectAltName=DNS:fixture.local,IP:127.0.0.1' > "$fixture/openssl.log" 2>&1
openssl req -x509 -newkey rsa:2048 -nodes -keyout "$fixture/changed-key.pem" -out "$fixture/changed-cert.pem" -days 1 -subj '/CN=fixture.local' -addext 'subjectAltName=DNS:fixture.local,IP:127.0.0.1' > "$fixture/changed-openssl.log" 2>&1
if [ -n "${CLIP_SERVER:-}" ]; then cp "$CLIP_SERVER" "$fixture/server"; else
cc -std=gnu11 -Wno-deprecated-declarations native/fixture_server.c -o "$fixture/server" $(pkg-config --cflags --libs freerdp-server3 winpr3)
fi
export RDP_MANAGER_TEST_CLIPBOARD=1 RDP_MANAGER_TEST_FILES=${RDP_MANAGER_TEST_FILES:-1,100,markers}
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
"$fixture/server" "$port" "$fixture/cert.pem" "$fixture/key.pem" "$fixture/input.log" "$fixture/ready" "$fixture/changed-cert.pem" "$fixture/changed-key.pem" > "$fixture/server.log" 2>&1 &
server_pid=$!
case "$RDP_MANAGER_TEST_FILES" in
  *relay*)
    RDP_MANAGER_SECOND_PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
    export RDP_MANAGER_SECOND_PORT
    "$fixture/server" "$RDP_MANAGER_SECOND_PORT" "$fixture/cert.pem" "$fixture/key.pem" "$fixture/second.log" "$fixture/ready2" "$fixture/changed-cert.pem" "$fixture/changed-key.pem" >"$fixture/server2.log" 2>&1 &
    second=$!
    for attempt in $(seq 1 50);do if [ -f "$fixture/ready2" ];then break;fi;sleep 0.1;done
    ;;
esac
for attempt in $(seq 1 50);do if [ -f "$fixture/ready" ];then break;fi;sleep 0.1;done
if [ -n "${CLIP_TEST:-}" ]; then
    set -- "$CLIP_TEST" clipboard_round_trip --ignored --nocapture
elif [ "$RDP_MANAGER_TEST_FILES" = crash ]; then
    # Cargo maps abnormal test exits to 101. Run the test binary directly.
    cargo test --locked --no-run --message-format=json >"$fixture/build.json"
    binary=$(python3 -c 'import json,sys
for obj in map(json.loads,sys.stdin):
    if obj.get("executable") and obj["target"]["name"] == "rdp-manager" and obj["profile"]["test"]:
        print(obj["executable"])' <"$fixture/build.json")
    set -- "$binary" clipboard_round_trip --ignored --nocapture
else
    set -- cargo test --locked clipboard_round_trip -- --ignored --nocapture
fi
if [ "$RDP_MANAGER_TEST_FILES" = crash ]; then
    rc=0
    "$@" >"$fixture/crash.log" 2>&1 || rc=$?
    test "$rc" = 86
    mount=$(sed -n 's/^crash mount //p' "$fixture/crash.log")
    test -n "$mount"
    for attempt in $(seq 1 50);do grep -Fq " $mount " /proc/self/mountinfo || break;sleep 0.1;done
    if grep -Fq " $mount " /proc/self/mountinfo;then exit 1;fi
    if [ -d "$mount" ];then rmdir "$mount" 2>/dev/null || test ! -d "$mount";fi
    echo "FUSE detached after process exit"
else
    "$@" || { tail -30 "$fixture/server.log"; exit 1; }
fi
grep '^ranges=' "$fixture/server.log" | tail -2 || true
