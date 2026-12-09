#!/usr/bin/env bash
# coturn reads the config each writer installs, and refuses a TURN allocation
# that carries no credentials. Runs coturn from the Ubuntu 24.04 package in a
# throwaway container, as the user its packaged unit runs as. Needs docker,
# python3 with jinja2 and PyYAML.
#
#   ops/ansible/roles/coturn/tests/config-read.sh
#
# Each writer's config is installed with the owner, group and mode that writer
# sets, read from the writer itself:
#   role, TURN off      roles/coturn (template + tasks)  -> Allocate ignored
#   role, TURN on       roles/coturn                     -> Allocate refused, 401
#   relay-server.yml    templates/turnserver.conf.j2      -> Allocate refused, 401
#   setup-vps.sh        its heredoc, chown and chmod     -> Allocate refused, 401
# Every case also needs: no "Cannot find config file", no config line coturn rejects.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
ANS=$(cd "$HERE/../../.." && pwd)
ROOT=$(cd "$ANS/../.." && pwd)
IMAGE="${COTURN_TEST_IMAGE:-docker.io/library/ubuntu:24.04}"
DOCKER="${DOCKER:-docker}"
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT

python3 - "$ANS" "$ROOT" "$W" <<'PY'
import os, re, sys, yaml, jinja2
ans, root, out = sys.argv[1:4]

def template_task(path, dest):
    """owner, group, mode of the template task that writes dest in a tasks or play file."""
    doc = yaml.safe_load(open(path))
    tasks = []
    def walk(x):
        if isinstance(x, list):
            for i in x: walk(i)
        elif isinstance(x, dict):
            t = x.get("ansible.builtin.template") or x.get("template")
            if isinstance(t, dict) and t.get("dest") == dest:
                tasks.append(t)
            for v in x.values(): walk(v)
    walk(doc)
    assert len(tasks) == 1, f"{path}: {len(tasks)} template tasks write {dest}"
    t = tasks[0]
    return t.get("owner", ""), t.get("group", ""), str(t.get("mode", ""))

def render(path, **v):
    env = jinja2.Environment(undefined=jinja2.StrictUndefined, keep_trailing_newline=True)
    return env.from_string(open(path).read()).render(**v)

role_perm = template_task(f"{ans}/roles/coturn/tasks/main.yml", "/etc/turnserver.conf")
relay_perm = template_task(f"{ans}/relay-server.yml", "/etc/turnserver.conf")
rv = dict(coturn_listening_port=3478, coturn_external_ip="", coturn_turn_secret_resolved="test-secret",
          coturn_realm="zagros", coturn_min_port=49152, coturn_max_port=65535)
cases = {
    "role-turn-off": (render(f"{ans}/roles/coturn/templates/turnserver.conf.j2", coturn_turn_enabled=False, **rv), role_perm, "no-answer"),
    "role-turn-on": (render(f"{ans}/roles/coturn/templates/turnserver.conf.j2", coturn_turn_enabled=True, **rv), role_perm, "error-401"),
    "relay-server": (render(f"{ans}/templates/turnserver.conf.j2", vps_public_ip="192.0.2.10", turn_secret="test-secret", domain="example.org"), relay_perm, "error-401"),
}
vps = open(f"{root}/ops/relay/setup-vps.sh").read()
m = re.search(r"sudo tee /etc/turnserver.conf > /dev/null << EOF\n(.*?)\nEOF\n", vps, re.S)
assert m, "setup-vps.sh: turnserver.conf heredoc not found"
body = m.group(1).replace("${VPS_PUBLIC_IP}", "192.0.2.10").replace("${TURN_SECRET}", "test-secret")
own = re.search(r"sudo chown (\S+):(\S+) /etc/turnserver.conf", vps)
mode = re.search(r"sudo chmod (\d+) /etc/turnserver.conf", vps)
cases["setup-vps"] = (body + "\n", (own.group(1) if own else "", own.group(2) if own else "", mode.group(1) if mode else ""), "error-401")
with open(f"{out}/cases", "w") as idx:
    for name, (conf, (o, g, md), want) in cases.items():
        conf = re.sub(r"^external-ip=.*\n", "", conf, flags=re.M)        # nothing to bind in the container
        conf = re.sub(r"^log-file=.*\n", "log-file=stdout\n", conf, flags=re.M)
        open(f"{out}/{name}.conf", "w").write(conf)
        idx.write(f"{name} {o or '-'} {g or '-'} {md or '-'} {want}\n")
PY

cat > "$W/alloc.py" <<'PY'
import os, socket, struct
tid = os.urandom(12)
attr = struct.pack("!HHI", 0x0019, 4, 17 << 24)  # REQUESTED-TRANSPORT: UDP
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.settimeout(3)
s.sendto(struct.pack("!HHI", 0x0003, len(attr), 0x2112A442) + tid + attr, ("127.0.0.1", 3478))
try:
    data = s.recv(2048)
except socket.timeout:
    print("no-answer"); raise SystemExit
kind = struct.unpack("!H", data[:2])[0]
if kind == 0x0103:
    print("allocate-success"); raise SystemExit
code, i = None, 20
while i + 4 <= len(data):
    at, ln = struct.unpack("!HH", data[i:i + 4])
    if at == 0x0009: code = data[i + 6] * 100 + data[i + 7]
    i += 4 + ln + (-ln % 4)
print(f"error-{code}" if kind == 0x0113 else f"type-{kind:#06x}")
PY

cat > "$W/in-container.sh" <<'SH'
set -eu
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null
apt-get install -y -qq coturn python3-minimal >/dev/null 2>&1
user=$(sed -n 's/^User=//p' /lib/systemd/system/coturn.service)
pass=0; fail=0
while read -r name owner group mode want; do
  cp "/t/$name.conf" /etc/turnserver.conf
  chown root:root /etc/turnserver.conf
  [ "$owner" = - ] || chown "$owner" /etc/turnserver.conf
  [ "$group" = - ] || chgrp "$group" /etc/turnserver.conf
  [ "$mode" = - ] || chmod "$mode" /etc/turnserver.conf
  runuser -u "$user" -- turnserver -c /etc/turnserver.conf --pidfile= >/tmp/log 2>&1 & p=$!
  sleep 2
  got=$(python3 /t/alloc.py)
  kill "$p"; wait "$p" 2>/dev/null || true
  why=""
  [ "$got" = "$want" ] || why="Allocate: $got, want $want"
  grep -qi 'cannot find config file' /tmp/log && why="$why; coturn found no config"
  grep -iE 'error|bad configuration|unknown option' /tmp/log >/tmp/bad && why="$why; rejected: $(head -1 /tmp/bad)"
  perm="$(stat -c '%U:%G %a' /etc/turnserver.conf)"
  if [ -z "$why" ]; then echo "PASS  $name ($perm, $user): $got"; pass=$((pass+1))
  else echo "FAIL  $name ($perm, $user): ${why#; }"; fail=$((fail+1)); fi
done < /t/cases
echo "coturn config-read: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
SH

"$DOCKER" run --rm -v "$W:/t:ro" "$IMAGE" bash /t/in-container.sh
