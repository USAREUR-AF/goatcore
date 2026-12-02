#!/usr/bin/env bash
# run-proof.sh — lab proof of the site installer (docs/design/site-installer.md, section 8).
#
#   run-proof.sh netboot|usb <record-dir>
#
# On one machine with docker and /dev/kvm, with no host change and no root: a docker
# bridge is the site LAN; a stand-in site DHCP server addresses it; the site installer
# container serves it (netboot), or writes a USB image (usb); a blank UEFI VM (OVMF,
# empty disk, no boot media) runs in a container on the same bridge. The VM installs
# unattended, reboots, is unlocked over SSH into its initramfs, is reached over SSH with
# the lab key, has its one-time passphrase replaced, and boots again on the new one.
# Every key and passphrase is made here for this run only, kept under the work
# directory, and never written to the record; logs are screened for them before copying.
#
# Environment: LAB_WORK (default ~/work/scratch/site-installer-lab), LAB_CACHE (the
# release cache, kept between runs; default ~/work/cache/site-installer), LAB_SLOT
# (1-9, keeps names apart; default 1), LAB_TIMEOUT_MIN (install wait, default 60),
# LAB_LAN_PREFIX (the lab LAN's /24, default 192.0.2; runs at once need different ones).
set -u
mode="${1:-}"; rec="${2:-}"
case "$mode" in netboot|usb) ;; *) echo "usage: $0 netboot|usb <record-dir>" >&2; exit 2 ;; esac
[ -n "$rec" ] || { echo "usage: $0 netboot|usb <record-dir>" >&2; exit 2; }
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../../.." && pwd)"
slot="${LAB_SLOT:-1}"
work="${LAB_WORK:-$HOME/work/scratch/site-installer-lab}/$mode-$slot"
cache="${LAB_CACHE:-$HOME/work/cache/site-installer}"
wait_min="${LAB_TIMEOUT_MIN:-60}"
net="si-lab-$slot"; site="si-site-$slot"; srv="si-srv-$slot"; cap="si-cap-$slot"; vm="si-vm-$slot"; op="si-op-$slot"
mac="00:00:5e:00:53:0$slot"; host="core-a-lab-north-vm"
# Image tags are per run: two runs at once on one Docker host must not retag each other's images.
itag="lab-$mode-$slot"
lan_prefix="${LAB_LAN_PREFIX:-192.0.2}"
mkdir -p "$rec" "$work" "$cache"
t0=$(date +%s)
steps="$rec/steps.tsv"; : > "$steps"
log() { printf '%s %s (%ss)\n' "$(date -u +%T)" "$*" "$(( $(date +%s) - t0 ))"; }
result() { printf '%s\t%s\t%s\n' "$1" "$2" "$3" >> "$steps"; log "$1 $2: $3"; }
die() { result FAIL "$1" "$2"; finish 1; }

cleanup() {
  docker rm -fv "$vm" "$cap" "$srv" "$site" "$op" >/dev/null 2>&1
  docker network rm "$net" >/dev/null 2>&1
}

# Copy a log into the record with every lab secret replaced by <redacted>.
screen_copy() {
  python3 - "$1" "$2" "$work/secrets" <<'PY'
import os, sys
src, dst, sdir = sys.argv[1:4]
data = open(src, "rb").read() if os.path.exists(src) else b""
for name in sorted(os.listdir(sdir)) if os.path.isdir(sdir) else []:
    for v in open(os.path.join(sdir, name), "rb").read().split(b"\n"):
        v = v.strip()
        if len(v) >= 16:
            data = data.replace(v, b"<redacted>")
for marker in (b"PRIVATE KEY",):
    if marker in data:
        data = b"".join(l for l in data.splitlines(True) if marker not in l)
open(dst, "wb").write(data)
PY
}

# Stop the capture (tcpdump is the capture container's first process, so stopping the
# container flushes the file) and read it from a fresh container.
captured=0
read_capture() {
  [ "$captured" -eq 1 ] && return 0
  captured=1
  : > "$work/dhcp-packets.txt"
  docker stop -t 5 "$cap" >/dev/null 2>&1
  [ -f "$work/out/dhcp.pcap" ] || return 0
  docker run --rm -v "$work/out:/cap:ro" --entrypoint tcpdump site-installer-lab-tools:"$itag" \
    -n -v -r /cap/dhcp.pcap > "$work/dhcp-packets.txt" 2>/dev/null
}

finish() {
  rc="$1"
  docker logs "$site" > "$work/site-dhcp.log" 2>&1
  docker logs "$srv" > "$work/installer.log" 2>&1
  read_capture
  docker cp "$vm:/out/serial.log" "$work/serial.log" >/dev/null 2>&1
  for f in site-dhcp.log installer.log dhcp-packets.txt serial.log; do screen_copy "$work/$f" "$rec/$f"; done
  docker exec "$site" cat /tmp/leases > "$rec/site-leases.txt" 2>/dev/null
  cleanup
  fails=$(awk -F'\t' '$1=="FAIL"' "$steps" | wc -l | tr -d ' ')
  passes=$(awk -F'\t' '$1=="PASS"' "$steps" | wc -l | tr -d ' ')
  if [ "$rc" -eq 0 ] && [ "$fails" -eq 0 ]; then log "PASS $mode proof: $passes steps"; else log "FAIL $mode proof: $fails failed, $passes passed"; rc=1; fi
  exit "$rc"
}
trap 'finish 1' INT TERM
cleanup

# ---- images
# The image's build context holds only the files its Dockerfile copies.
rm -rf "$work/ctx"; mkdir -p "$work/ctx/ops/bootstrap/site-installer" "$work/ctx/ops/bootstrap/autoinstall"
cp "$repo/ops/bootstrap/site-installer/Dockerfile" "$repo/ops/bootstrap/site-installer/site-installer.py" "$work/ctx/ops/bootstrap/site-installer/"
cp "$repo/ops/bootstrap/autoinstall/user-data-netboot.yaml" "$work/ctx/ops/bootstrap/autoinstall/"
docker build -q -f "$work/ctx/ops/bootstrap/site-installer/Dockerfile" -t site-installer:"$itag" "$work/ctx" > "$rec/image-id.txt" \
  || die image "site-installer image did not build"
docker build -q -t site-installer-lab-tools:"$itag" "$here/tools" >/dev/null || die image "lab tools image did not build"
docker build -q -t site-installer-lab-vm:"$itag" "$here/vm" >/dev/null || die image "lab VM image did not build"
{
  echo "goatcore $(git -C "$repo" rev-parse HEAD)"
  echo "site-installer image $(cat "$rec/image-id.txt")"
  docker run --rm --entrypoint sh site-installer:"$itag" -c 'echo "dnsmasq $(dnsmasq --version | head -1 | cut -d" " -f3)"; echo "shim-signed $(cat /usr/lib/shim/VERSION)"; echo "grub-efi-amd64-signed $(cat /usr/lib/grub/x86_64-efi-signed/VERSION)"'
  docker run --rm site-installer-lab-vm:"$itag" sh -c 'qemu-system-x86_64 --version | head -1; echo "ovmf $(dpkg-query -W -f "\${Version}" ovmf)"'
  echo "docker $(docker version --format '{{.Server.Version}}')"
} > "$rec/versions.txt"
result PASS image "images built ($(cut -c1-19 "$rec/image-id.txt"))"

# ---- release
docker run --rm -v "$cache:/cache" site-installer:"$itag" fetch > "$work/fetch.log" 2>&1 || { cp "$work/fetch.log" "$rec/"; die fetch "fetch failed"; }
cp "$work/fetch.log" "$rec/fetch.log"
python3 -c 'import json,sys; r=json.load(open(sys.argv[1])); print("iso", r["iso"], r["iso_sha256"])' "$cache/release.json" >> "$rec/versions.txt"
result PASS fetch "$(tail -1 "$work/fetch.log")"

# ---- lab-only secrets and box file
rm -rf "$work/secrets" "$work/config" "$work/state" "$work/out"
mkdir -p "$work/secrets" "$work/config" "$work/state" "$work/out"
chmod 700 "$work/secrets" "$work/state"
ssh-keygen -q -t ed25519 -N '' -C lab-operator -f "$work/secrets/lab_key" || die keys "ssh-keygen failed"
cp "$work/secrets/lab_key.pub" "$work/config/authorized_keys"
head -c 32 /dev/urandom | base64 | tr -d '/+=\n' | head -c 32 > "$work/secrets/stored-value"
cat > "$work/config/site-installer.yaml" <<EOF
schema: site-installer/v1
interface: eth0
address: $lan_prefix.10/24
http_port: 8080
authorized_keys_file: /config/authorized_keys
kernel_args: console=ttyS0,115200
boxes:
  - mac: "$mac"
    hostname: $host
EOF
result PASS lab-values "lab key, stored value and box file made for this run only"

# ---- the LAN
docker network create --driver bridge --subnet "$lan_prefix.0/24" --gateway "$lan_prefix.1" "$net" >/dev/null || die lan "network create failed"
docker run -d --name "$site" --network "$net" --ip "$lan_prefix.2" --cap-add NET_ADMIN site-installer-lab-tools:"$itag" \
  dnsmasq --no-daemon --interface=eth0 --dhcp-authoritative --dhcp-range="$lan_prefix.100,$lan_prefix.150,1h" \
  --dhcp-option=3,"$lan_prefix.1" --dhcp-option=6,"$lan_prefix.2" --dhcp-leasefile=/tmp/leases --log-dhcp >/dev/null \
  || die lan "stand-in site DHCP did not start"
docker run -d --name "$op" --network "$net" --ip "$lan_prefix.5" -v "$work/secrets:/secrets:ro" \
  -v "$repo/ops/bootstrap/site-installer:/tool:ro" --entrypoint sleep site-installer-lab-tools:"$itag" infinity >/dev/null \
  || die lan "operator container did not start"
result PASS lan "bridge $net $lan_prefix.0/24, stand-in site DHCP and DNS at .2 (range .100-.150), operator at .5"

# ---- the installer (netboot) or the stick (usb)
usb_args=""
if [ "$mode" = netboot ]; then
  docker run -d --name "$srv" --network "$net" --ip "$lan_prefix.10" --cap-add NET_ADMIN \
    -v "$work/config:/config:ro" -v "$cache:/cache:ro" -v "$work/state:/state" site-installer:"$itag" serve >/dev/null \
    || die installer "installer container did not start"
  docker run -d --name "$cap" --network "container:$srv" --cap-add NET_ADMIN --cap-add NET_RAW -v "$work/out:/cap" \
    --entrypoint tcpdump site-installer-lab-tools:"$itag" -i eth0 -n -s0 -w /cap/dhcp.pcap 'udp port 67 or udp port 68 or udp port 4011' >/dev/null
  sleep 3
  docker logs "$srv" 2>&1 | grep -q 'site-installer: serving' || die installer "installer did not start serving: $(docker logs "$srv" 2>&1 | tail -2 | tr '\n' ' ')"
  result PASS installer "serving on eth0 $lan_prefix.10 for $host ($mac) only"
  # The machine's report path (its token is a lab secret: screened out of every record). The
  # answer file it is read from is removed once the machine reports.
  docker exec "$srv" sh -c "grep -o 'host-keys/[A-Za-z0-9_-]*' /srv/site-installer/http/boxes/$(echo "$mac" | tr : -)/user-data" \
    | head -1 > "$work/secrets/report-path"
else
  docker run --rm -v "$work/config:/config:ro" -v "$cache:/cache:ro" -v "$work/state:/state" -v "$work/out:/usbout" \
    site-installer:"$itag" make-usb --hostname "$host" --output /usbout/stick.img > "$work/make-usb.log" 2>&1 \
    || { cp "$work/make-usb.log" "$rec/"; die usb-image "make-usb failed"; }
  result PASS usb-image "$(tail -1 "$work/make-usb.log") ($(du -h "$work/out/stick.img" | cut -f1))"
  usb_args="-device qemu-xhci -drive if=none,id=stick,format=raw,readonly=on,file=/usbout/stick.img -device usb-storage,drive=stick"
fi
# The installer's state files are root's, mode 0600: read the one-time value through it.
docker run --rm -v "$work/state:/state:ro" --entrypoint cat site-installer:"$itag" "/state/$host.install-pass" > "$work/secrets/one-time-value" \
  && [ -s "$work/secrets/one-time-value" ] || die one-time-value "the installer wrote no one-time passphrase for $host"
chmod 600 "$work/secrets/one-time-value"

# ---- the blank VM
docker run -d --name "$vm" --network "$net" --device /dev/kvm --device /dev/net/tun --cap-add NET_ADMIN \
  -v "$work/out:/usbout:ro" -e MAC="$mac" -e USB_ARGS="$usb_args" site-installer-lab-vm:"$itag" >/dev/null \
  || die vm "VM container did not start"
result PASS vm "blank UEFI VM: OVMF, empty 20G disk, no boot media$( [ "$mode" = usb ] && echo ', virtual USB stick attached'), MAC $mac"

ip=""
for _ in $(seq 1 60); do
  ip=$(docker exec "$site" awk -v m="$mac" '$2==m{print $3}' /tmp/leases 2>/dev/null | head -1)
  [ -n "$ip" ] && break; sleep 5
done
[ -n "$ip" ] || die address "the VM got no lease from the stand-in site DHCP in 5 min"
result PASS address "VM leased $ip from the stand-in site DHCP"

# ---- install, reboot, unlock over SSH
# shellcheck disable=SC2086 # hk_opts is a list of options
opssh() { docker exec -i "$op" ssh -i /secrets/lab_key -o BatchMode=yes $hk_opts -o ConnectTimeout=10 -o LogLevel=ERROR "$@"; }
port_open() { docker exec "$op" sh -c "timeout 3 bash -c '</dev/tcp/$1/$2'" >/dev/null 2>&1; }
# Host keys: on a network install, only those the machine reported to the installer at
# install time are trusted. A USB install has no installer to report to: first use.
hk_opts="-o StrictHostKeyChecking=yes -o UserKnownHostsFile=/secrets/known_hosts"
[ "$mode" = usb ] && hk_opts="-o StrictHostKeyChecking=accept-new -o UserKnownHostsFile=/tmp/known_hosts"
known_hosts() {
  [ "$mode" = usb ] && return 0
  kf="$work/state/$host.host-keys"
  [ -s "$kf" ] || return 1
  [ "$(awk '$1=="initramfs" || $1=="sshd"' "$kf" | wc -l)" -eq 2 ] || return 1
  # Every address leased to the MAC, since each boot stage may hold its own lease.
  : > "$work/secrets/known_hosts"
  for a in $(docker exec "$site" awk -v m="$mac" '$2==m{print $3}' /tmp/leases 2>/dev/null) "$ip"; do
    awk -v ip="$a" '$1=="initramfs"{print "[" ip "]:2222", $2, $3} $1=="sshd"{print ip, $2, $3}' "$kf" >> "$work/secrets/known_hosts"
  done
}
# The initramfs, the live installer and the installed system may each hold a lease for the
# MAC (each with its own DHCP client id): find the leased address that has the port open.
open_at() {
  for a in $(docker exec "$site" awk -v m="$mac" '$2==m{print $3}' /tmp/leases 2>/dev/null); do
    if port_open "$a" "$1"; then ip="$a"; return 0; fi
  done
  return 1
}
# Every two minutes of waiting: the VM's last console line, screened like the record.
progress() {
  docker cp "$vm:/out/serial.log" "$work/serial.now" >/dev/null 2>&1 || return 0
  screen_copy "$work/serial.now" "$work/serial.screened"
  log "waiting: $(wc -l < "$work/serial.screened" | tr -d ' ') console lines; last: $(tr -d '\r' < "$work/serial.screened" | grep -v '^[[:space:]]*$' | tail -1 | cut -c1-150)"
  # The installer has stopped for good: say where, and stop waiting.
  stop_line=$(grep -m1 -E 'An error occurred\. Press enter|Unable to find a live file system|No space left on device|Kernel panic' "$work/serial.screened")
  if [ -n "$stop_line" ]; then die install-and-unlock "the installer stopped: $(echo "$stop_line" | tr -d '\r' | cut -c1-200)"; fi
}
unlock_with() {
  # The dropbear key may run cryptroot-unlock only. Without a terminal it takes its whole
  # standard input as the passphrase, so the files hold the value with no newline.
  n=0
  for _ in $(seq 1 "$((wait_min * 6))"); do
    open_at 2222 && break; sleep 10
    n=$((n + 1))
    if [ $((n % 12)) -eq 0 ]; then progress; fi
  done
  open_at 2222 || return 1
  known_hosts || return 3
  docker exec -i "$op" sh -c "ssh -p 2222 -i /secrets/lab_key -o BatchMode=yes $hk_opts -o LogLevel=ERROR root@$ip < /secrets/$1" > "$work/unlock-$1.log" 2>&1
  for _ in $(seq 1 36); do open_at 22 && { known_hosts; return 0; }; sleep 5; done
  return 2
}
unlock_with one-time-value; rc=$?
[ "$mode" = usb ] || [ "$rc" -eq 3 ] || result PASS host-keys "the machine reported its sshd and initramfs host keys to the installer; every SSH connection below checks them strictly"
if [ "$mode" = netboot ] && [ "$rc" -ne 3 ]; then
  # Another machine on the LAN (the operator container, .5) posts a host-key report to the
  # machine's real report path, token included: refused, and logged with its address.
  rpath=$(cat "$work/secrets/report-path")
  mdash=$(echo "$mac" | tr : -)
  # Once the machine has reported, its answer file is not served to anyone, nor kept.
  code=$(docker exec "$op" curl -s -o /dev/null -w '%{http_code}' "http://$lan_prefix.10:8080/boxes/$mdash/user-data")
  if [ "$code" = 404 ] && ! docker exec "$srv" test -e "/srv/site-installer/http/boxes/$mdash/user-data"; then
    result PASS answer-file-retired "after the machine's report the answer file is gone: HTTP 404, and no file on the installer"
  else
    result FAIL answer-file-retired "after the machine's report the answer file still answers HTTP $code or is still on the installer"
  fi
  fake="sshd ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI$(printf 'A%.0s' $(seq 1 43))"
  code=$(docker exec "$op" curl -s -o /dev/null -w '%{http_code}' --data-binary "$fake" \
    "http://$lan_prefix.10:8080/boxes/$mdash/$rpath")
  if [ "$code" = 403 ] && docker logs "$srv" 2>&1 | grep -q "REFUSED a host-key report .* from $lan_prefix.5 (MAC" \
     && ! docker logs "$srv" 2>&1 | grep -q WITHDRAWN; then
    result PASS report-from-elsewhere-refused "a report from $lan_prefix.5 (another MAC) to the machine's report path, token included, got 403 and was logged with its address and MAC; after the machine's own report it withdrew nothing"
  else
    result FAIL report-from-elsewhere-refused "got HTTP $code for a report from $lan_prefix.5"
  fi
fi
case $rc in
  0) result PASS install-and-unlock "installed unattended, rebooted, dropbear on $ip:2222, cryptroot-unlock over SSH with the one-time value, sshd answered" ;;
  1) die install-and-unlock "no dropbear on :2222 within $wait_min min (serial.log has the install)" ;;
  3) die host-keys "the machine reported no sshd and initramfs host key to the installer" ;;
  *) screen_copy "$work/unlock-one-time-value.log" "$rec/unlock.log"; die install-and-unlock "unlock sent, sshd did not answer in 3 min" ;;
esac

got=$(opssh "goat@$ip" 'hostname; lsblk -rno FSTYPE | grep -c crypto_LUKS; sudo -n true && echo sudo-ok' 2>&1 | tr '\n' ' ')
case "$got" in
  "$host 1 sudo-ok "*) result PASS ssh "goat@$ip with the lab key: hostname $host, one crypto_LUKS device, sudo -n works" ;;
  *) die ssh "reached $ip but got: $got" ;;
esac
opssh "goat@$ip" 'sudo -n cat /etc/dropbear/initramfs/authorized_keys | cut -c1-60; grep ^GRUB_CMDLINE_LINUX= /etc/default/grub; lsblk -o NAME,FSTYPE,SIZE,TYPE' > "$work/target-state.txt" 2>&1
screen_copy "$work/target-state.txt" "$rec/target-state.txt"
# Where the installed system keeps the one-time value (sent on standard input, never on a
# command line): recorded, not judged; it stops opening the disk at the next step.
kept=$(opssh "goat@$ip" 'sudo -n grep -rlF -f /dev/stdin /var/log /etc /root 2>/dev/null | tr "\n" " "' < "$work/secrets/one-time-value")
result INFO one-time-value-on-target "files on the installed system that hold the one-time value: ${kept:-none}"

# ---- one-time value replaced by the stored value
docker exec -e CIP_SSH_OPTS="-i /secrets/lab_key $hk_opts -o LogLevel=ERROR" "$op" bash /tool/change-install-passphrase.sh "goat@$ip" /secrets/one-time-value /secrets/stored-value > "$work/change.log" 2>&1
crc=$?
screen_copy "$work/change.log" "$rec/change-install-passphrase.log"
if [ "$crc" -eq 0 ] && grep -q 'one-time passphrase opens .*: no' "$work/change.log" && grep -q 'stored passphrase opens .*: yes' "$work/change.log"; then
  result PASS change-passphrase "luksChangeKey to the stored value; the one-time value no longer opens the disk"
else
  die change-passphrase "change-install-passphrase.sh exit $crc: $(tail -2 "$rec/change-install-passphrase.log" | tr '\n' ' ')"
fi

# ---- the stored value opens it at boot; the one-time value does not
opssh "goat@$ip" 'sudo -n systemctl reboot' >/dev/null 2>&1
sleep 20
unlock_with one-time-value; rc=$?
if [ "$rc" -eq 0 ]; then die reboot "the one-time value still unlocked the disk at boot"; fi
result PASS one-time-refused "after reboot, the one-time value sent over SSH did not unlock the disk"
docker exec "$op" sh -c "ssh -p 2222 -i /secrets/lab_key -o BatchMode=yes $hk_opts -o LogLevel=ERROR root@$ip < /secrets/stored-value" > "$work/unlock-stored.log" 2>&1
ok=1; for _ in $(seq 1 36); do open_at 22 && { known_hosts; ok=0; break; }; sleep 5; done
[ "$ok" -eq 0 ] || die reboot "the stored value did not unlock the disk at boot"
got=$(opssh "goat@$ip" hostname 2>&1)
[ "$got" = "$host" ] || die reboot "after unlock with the stored value, hostname read $got"
result PASS stored-unlocks "after reboot, the stored value over SSH unlocked the disk; goat@$ip answers as $host"

# ---- proxy-DHCP only (netboot)
if [ "$mode" = netboot ]; then
  docker logs "$srv" > "$work/installer.log" 2>&1
  offers=$(grep -cE 'DHCP(OFFER|ACK)\(eth0\) [0-9]' "$work/installer.log")
  proxied=$(grep -ciE "PXE\\(eth0\\) $mac proxy|proxy.*$mac|$mac.*proxy" "$work/installer.log")
  read_capture
  from_srv=$(grep -c "^[^ ]* IP .*$lan_prefix\\.10\\.67 >\\|^ *$lan_prefix\\.10\\.67 >\\|^ *$lan_prefix\\.10\\.4011 >" "$work/dhcp-packets.txt")
  yiaddr=$(awk -v s="$lan_prefix.10." '/^ *[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+ >/{src=(index($1,s)==1)} src && /Your-IP/' "$work/dhcp-packets.txt" | wc -l | tr -d ' ')
  if [ "$offers" -eq 0 ] && [ "$proxied" -gt 0 ] && [ "$from_srv" -gt 0 ] && [ "$yiaddr" -eq 0 ]; then
    result PASS proxy-only "installer log: $proxied proxy replies, 0 DHCPOFFER/DHCPACK with an address; packets: $from_srv DHCP replies from $lan_prefix.10, none carries a Your-IP"
  else
    result FAIL proxy-only "offers=$offers proxied=$proxied replies=$from_srv with-Your-IP=$yiaddr"
  fi
fi
finish 0
