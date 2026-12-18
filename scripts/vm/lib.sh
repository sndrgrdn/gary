# shellcheck shell=bash disable=SC2034
# Shared by scripts/vm-*.sh for Gary live macOS 27 Tart VM verification.
# Source it; do not run it.
#
# Environment:
#   GARY_VM           working VM name (default gary27)
#   GARY_VM_CLEAN     clean snapshot clone (default <GARY_VM>-clean)
#   GARY_VM_IMAGE     base image for vm-setup (default ghcr.io/cirruslabs/macos-golden-gate-base:latest)
#   GARY_VM_USER      guest username (default admin)
#   GARY_VM_PASSWORD  guest password used once when tart-guest-agent is absent (default admin)
#   GARY_VM_CPU, GARY_VM_MEMORY  VM resources (default 4 cores, 8192 MB)
#   GARY_VM_DRY_RUN=1 print commands instead of running them

VM_REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VM_NAME="${GARY_VM:-gary27}"
VM_CLEAN="${GARY_VM_CLEAN:-$VM_NAME-clean}"
VM_IMAGE="${GARY_VM_IMAGE:-ghcr.io/cirruslabs/macos-golden-gate-base:latest}"
VM_MACOS_MAJOR=27
VM_USER="${GARY_VM_USER:-admin}"
VM_CPU="${GARY_VM_CPU:-4}"
VM_MEMORY="${GARY_VM_MEMORY:-8192}"
VM_STATE="$VM_REPO/tmp/vm"
VM_KEY="$VM_STATE/id_ed25519"
VM_KNOWN="$VM_STATE/known_hosts-$VM_NAME"
VM_DRY="${GARY_VM_DRY_RUN:-0}"
VM_DRY_IP=192.0.2.10

vm_log() { echo "[$(date +%H:%M:%S)] $*" >&2; }
vm_die() { vm_log "error: $*"; exit 1; }
vm_dry() { [[ "$VM_DRY" == 1 ]]; }

vm_show() {
  local out="+" arg
  for arg in "$@"; do out+=" $(printf '%q' "$arg")"; done
  echo "$out" >&2
}

vm_run() {
  if vm_dry; then vm_show "$@"; return 0; fi
  "$@"
}

vm_tart_bin() {
  if [[ -n "${TART:-}" ]]; then echo "$TART"; return; fi
  if command -v tart >/dev/null 2>&1; then command -v tart; return; fi
  for candidate in \
    "/opt/homebrew/bin/tart" \
    "/Applications/tart.app/Contents/MacOS/tart" \
    "$HOME/Applications/tart.app/Contents/MacOS/tart"; do
    if [[ -x "$candidate" ]]; then echo "$candidate"; return; fi
  done
  if vm_dry; then echo tart; return; fi
  vm_die "no tart: set TART or put tart on PATH"
}
VM_TART="$(vm_tart_bin)"

vm_tart() { vm_run "$VM_TART" "$@"; }

vm_tart_query() {
  if vm_dry && ! [[ -x "$VM_TART" ]]; then return 0; fi
  "$VM_TART" "$@"
}

vm_owned() { [[ -f "$VM_STATE/owned/$1" ]]; }
vm_claim() {
  if vm_dry; then vm_show touch "$VM_STATE/owned/$1"; return; fi
  mkdir -p "$VM_STATE/owned" && touch "$VM_STATE/owned/$1"
}
vm_unclaim() {
  if vm_dry; then vm_show rm -f "$VM_STATE/owned/$1"; return; fi
  rm -f "$VM_STATE/owned/$1"
}

vm_exists() {
  local names
  names="$(vm_tart_query list --quiet 2>/dev/null)" || vm_die "tart could not list VMs"
  grep -qxF -- "$1" <<<"$names"
}

vm_running() {
  vm_tart_query list --format json 2>/dev/null | python3 -c '
import json, sys
try:
    vms = json.load(sys.stdin)
except ValueError:
    sys.exit(1)
up = lambda v: v.get("State") == "running" or v.get("Running") is True
sys.exit(0 if any(v.get("Name") == sys.argv[1] and up(v) for v in vms) else 1)
' "$1" 2>/dev/null
}

vm_require_owned() {
  if vm_exists "$1" && ! vm_owned "$1"; then
    vm_die "VM $1 exists but was not created by these scripts; left alone. Set GARY_VM to another name."
  fi
}

vm_stop() {
  local name="$1"
  vm_require_owned "$name"
  if vm_dry || vm_running "$name"; then
    vm_log "stopping $name"
    vm_tart stop "$name" --timeout 60 || true
  fi
}

vm_delete() {
  local name="$1"
  vm_require_owned "$name"
  if vm_dry || vm_exists "$name"; then
    vm_stop "$name"
    vm_log "deleting $name"
    vm_tart delete "$name"
  fi
  vm_unclaim "$name"
}

vm_key() {
  if [[ -f "$VM_KEY" ]]; then return; fi
  if vm_dry; then vm_show ssh-keygen -q -t ed25519 -N '' -C gary-vm -f "$VM_KEY"; return; fi
  mkdir -p "$VM_STATE"
  ssh-keygen -q -t ed25519 -N '' -C gary-vm -f "$VM_KEY"
  vm_log "created project VM key $VM_KEY"
}

VM_SSH_OPTS=(-F /dev/null -i "$VM_KEY" -o IdentitiesOnly=yes -o BatchMode=yes
  -o UserKnownHostsFile="$VM_KNOWN" -o GlobalKnownHostsFile=/dev/null -o StrictHostKeyChecking=accept-new
  -o ConnectTimeout=10 -o ServerAliveInterval=15 -o LogLevel=ERROR)

vm_ip() {
  if vm_dry; then echo "$VM_DRY_IP"; return; fi
  "$VM_TART" ip "$VM_NAME" --wait "${1:-5}"
}

vm_ssh() {
  local ip="$1"; shift
  vm_run ssh "${VM_SSH_OPTS[@]}" "$VM_USER@$ip" "$@"
}

vm_ssh_script() {
  local ip="$1" file="$2"; shift 2
  local remote="${VM_REMOTE_ENV:-} bash -s --" arg
  for arg in "$@"; do remote+=" $(printf '%q' "$arg")"; done
  if vm_dry; then vm_show ssh "${VM_SSH_OPTS[@]}" "$VM_USER@$ip" "$remote" "<" "$file"; return 0; fi
  # shellcheck disable=SC2029
  ssh "${VM_SSH_OPTS[@]}" "$VM_USER@$ip" "$remote" <"$file"
}

vm_put() {
  local ip="$1" dir="$2"; shift 2
  vm_ssh "$ip" "mkdir -p $dir"
  vm_run scp -q "${VM_SSH_OPTS[@]}" "$@" "$VM_USER@$ip:$dir/"
}

vm_get() {
  vm_run scp -q "${VM_SSH_OPTS[@]}" "$VM_USER@$1:$2" "$3"
}

vm_put_tree() {
  local ip="$1" src="$2" dest="$3"
  if vm_dry; then
    vm_show tar -C "$(dirname "$src")" -cf - "$(basename "$src")" "|" ssh "${VM_SSH_OPTS[@]}" "$VM_USER@$ip" \
      "mkdir -p $dest && tar -C $dest -xf -"
    return
  fi
  # shellcheck disable=SC2029
  tar -C "$(dirname "$src")" -cf - "$(basename "$src")" |
    ssh "${VM_SSH_OPTS[@]}" "$VM_USER@$ip" "mkdir -p $dest && tar -C $dest -xf -"
}

vm_wait_ssh() {
  local ip="$1" i
  if vm_dry; then vm_show ssh "${VM_SSH_OPTS[@]}" "$VM_USER@$ip" true; return; fi
  for i in $(seq 1 60); do
    if ssh "${VM_SSH_OPTS[@]}" -o ConnectTimeout=5 "$VM_USER@$ip" true 2>/dev/null; then
      vm_log "ssh up after ${i} tries"
      return
    fi
    sleep 3
  done
  vm_die "no ssh to $ip after 3 minutes"
}

vm_up() {
  vm_require_owned "$VM_NAME"
  if ! vm_dry && ! vm_exists "$VM_NAME"; then
    vm_die "no VM $VM_NAME: run scripts/vm-setup.sh (or scripts/vm-reset.sh when $VM_CLEAN exists)"
  fi
  if vm_dry || ! vm_running "$VM_NAME"; then
    vm_log "booting $VM_NAME headless (log: tmp/vm/$VM_NAME.run.log)"
    if vm_dry; then
      vm_show nohup "$VM_TART" run --no-graphics --no-audio --no-clipboard "$VM_NAME" ">" "$VM_STATE/$VM_NAME.run.log" "2>&1" "&"
    else
      mkdir -p "$VM_STATE"
      nohup "$VM_TART" run --no-graphics --no-audio --no-clipboard "$VM_NAME" >"$VM_STATE/$VM_NAME.run.log" 2>&1 &
      disown
    fi
  fi
  local ip
  ip="$(vm_ip 180)" || vm_die "$VM_NAME has no IP after 3 minutes"
  vm_wait_ssh "$ip"
  echo "$ip"
}

# shellcheck disable=SC2016
VM_GUEST_GUARD='[ "$(sysctl -n kern.hv_vmm_present 2>/dev/null)" = 1 ] || { echo "refusing: not inside a virtual machine" >&2; exit 97; }'

vm_timestamp() { date +%Y%m%d-%H%M%S; }