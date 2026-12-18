#!/bin/bash
# Prepares a fresh macOS 27 guest for live Gary verification (TCC grants, awake, helper tools).
set -u
[ "$(sysctl -n kern.hv_vmm_present 2>/dev/null)" = 1 ] || { echo "refusing: not inside a virtual machine" >&2; exit 97; }

major="${1:?expected macOS major version}"
shift
bundle_ids=("$@")
fail=0
say() { echo "guest: $*"; }

version="$(sw_vers -productVersion)"
if [ "${version%%.*}" != "$major" ]; then
  echo "guest runs macOS $version, not $major" >&2
  exit 1
fi
say "macOS $version ($(sw_vers -buildVersion)), $(uname -m)"

for tool in python3 swiftc sqlite3; do
  if ! xcrun --find "$tool" >/dev/null 2>&1 && ! command -v "$tool" >/dev/null 2>&1; then
    echo "guest has no $tool (need Cirrus base image with Xcode CLT)" >&2
    exit 1
  fi
done

sudo_() {
  if sudo -n true 2>/dev/null; then sudo "$@"; else echo "${GARY_VM_PASSWORD:-admin}" | sudo -S "$@"; fi
}

# Grant Accessibility, Screen Recording, PostEvent, ListenEvent to sshd-keygen-wrapper and com.sndrgrdn.gary.
tcc="/Library/Application Support/com.apple.TCC/TCC.db"
wrapper="/usr/libexec/sshd-keygen-wrapper"
rows=""
for service in kTCCServiceAccessibility kTCCServiceScreenCapture kTCCServicePostEvent kTCCServiceListenEvent; do
  rows+="INSERT OR REPLACE INTO access (service, client, client_type, auth_value, auth_reason, auth_version, flags, last_modified) VALUES ('$service', '$wrapper', 1, 2, 4, 1, 0, strftime('%s','now'));"
done
for id in "${bundle_ids[@]}"; do
  for service in kTCCServiceAccessibility kTCCServiceScreenCapture kTCCServiceListenEvent kTCCServicePostEvent; do
    rows+="INSERT OR REPLACE INTO access (service, client, client_type, auth_value, auth_reason, auth_version, flags, last_modified) VALUES ('$service', '$id', 0, 2, 4, 1, 0, strftime('%s','now'));"
  done
done

written=0
for _ in 1 2 3 4 5; do
  if sudo_ sqlite3 "$tcc" ".timeout 10000" "$rows"; then written=1; break; fi
  sleep 2
done
if [ "$written" = 1 ]; then
  granted="$(sudo_ sqlite3 "$tcc" ".timeout 10000" "SELECT count(*) FROM access WHERE client IN ('$wrapper','${bundle_ids[0]}') AND auth_value = 2;")"
  say "TCC rows granted: $granted"
  sudo_ killall tccd 2>/dev/null || true
else
  echo "could not write TCC.db (is SIP enabled?)" >&2
  fail=1
fi

# Keep display awake & prevent screensaver/restore windows.
sudo_ pmset -a sleep 0 displaysleep 0 disksleep 0 >/dev/null || true
defaults -currentHost write com.apple.screensaver idleTime -int 0
defaults write com.apple.loginwindow TALLogoutSavesState -bool false
defaults write com.apple.loginwindow LoginwindowLaunchesRelaunchApps -bool false

# Build helper tools.
mkdir -p ~/gary-vm/bin
for source in ~/gary-vm/tools/*.swift; do
  [ -e "$source" ] || continue
  name="$(basename "$source" .swift)"
  if swiftc -O "$source" -o ~/gary-vm/bin/"$name" 2>&1 | grep -i error; then
    fail=1
  else
    say "built $name"
  fi
done

if [ "$(stat -f %Su /dev/console)" != "$(id -un)" ]; then
  echo "no GUI session for $(id -un): turn on automatic login" >&2
  fail=1
fi
say "done"
exit "$fail"