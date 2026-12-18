#!/usr/bin/env bash
# Creates $GARY_VM (default gary27) from $GARY_VM_IMAGE (Cirrus macOS 27 base), installs SSH key,
# grants TCC permissions for com.sndrgrdn.gary and screencapture, builds click helper, and saves
# a clean snapshot ($GARY_VM-clean) for fast scripts/vm-reset.sh.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=vm/lib.sh
source "$(dirname "$0")/vm/lib.sh"

vm_log "VM $VM_NAME, clean snapshot $VM_CLEAN, image $VM_IMAGE"
vm_require_owned "$VM_NAME"
vm_require_owned "$VM_CLEAN"
vm_key

vm_delete "$VM_CLEAN"
vm_delete "$VM_NAME"

vm_log "cloning $VM_IMAGE"
vm_tart clone "$VM_IMAGE" "$VM_NAME"
vm_claim "$VM_NAME"
vm_tart set "$VM_NAME" --cpu "$VM_CPU" --memory "$VM_MEMORY"
vm_run rm -f "$VM_KNOWN"

if vm_dry; then
  vm_show nohup "$VM_TART" run --no-graphics --no-audio --no-clipboard "$VM_NAME" ">" "$VM_STATE/$VM_NAME.run.log" "2>&1" "&"
else
  mkdir -p "$VM_STATE"
  nohup "$VM_TART" run --no-graphics --no-audio --no-clipboard "$VM_NAME" >"$VM_STATE/$VM_NAME.run.log" 2>&1 &
  disown
fi
IP="$(vm_ip 300)" || vm_die "$VM_NAME has no IP after 5 minutes"
vm_log "address $IP"

pub="$(cat "$VM_KEY.pub" 2>/dev/null || echo 'ssh-ed25519 DRYRUN gary-vm')"
install_key="mkdir -p ~/.ssh && chmod 700 ~/.ssh && touch ~/.ssh/authorized_keys && (grep -qxF '$pub' ~/.ssh/authorized_keys || echo '$pub' >> ~/.ssh/authorized_keys) && chmod 600 ~/.ssh/authorized_keys"
agent=0
if vm_dry; then
  vm_tart exec "$VM_NAME" /bin/zsh -lc "$install_key"
  agent=1
else
  for i in $(seq 1 24); do
    if "$VM_TART" exec "$VM_NAME" /usr/bin/true >/dev/null 2>&1; then
      vm_log "guest agent up after $i tries"
      "$VM_TART" exec "$VM_NAME" /bin/zsh -lc "$install_key"
      agent=1
      break
    fi
    sleep 5
  done
fi
if [[ "$agent" == 0 ]]; then
  vm_log "no guest agent: installing key via SSH password"
  askpass="$VM_STATE/askpass.sh"
  printf '#!/bin/sh\nprintf "%%s\\n" "${GARY_VM_PASSWORD:-admin}"\n' >"$askpass"
  chmod 700 "$askpass"
  for i in $(seq 1 60); do
    if SSH_ASKPASS="$askpass" SSH_ASKPASS_REQUIRE=force DISPLAY=none \
      ssh -F /dev/null -o UserKnownHostsFile="$VM_KNOWN" -o GlobalKnownHostsFile=/dev/null \
      -o StrictHostKeyChecking=accept-new -o PreferredAuthentications=password,keyboard-interactive \
      -o ConnectTimeout=5 -o LogLevel=ERROR "$VM_USER@$IP" "$install_key" </dev/null; then
      break
    fi
    [[ "$i" == 60 ]] && vm_die "could not install key by password"
    sleep 5
  done
fi
vm_wait_ssh "$IP"

vm_put "$IP" gary-vm/tools "$VM_REPO"/scripts/vm/tools/*.swift
bundle_id="$(plutil -extract CFBundleIdentifier raw -o - "$VM_REPO/Resources/Info.plist")"
VM_REMOTE_ENV="GARY_VM_PASSWORD=$(printf '%q' "${GARY_VM_PASSWORD:-admin}")" \
  vm_ssh_script "$IP" "$VM_REPO/scripts/vm/guest/setup.sh" "$VM_MACOS_MAJOR" "$bundle_id" ||
  vm_die "guest setup failed ($VM_NAME left running for inspection)"

vm_ssh "$IP" 'sudo -n shutdown -h now >/dev/null 2>&1 || true' || true
if ! vm_dry; then
  for _ in $(seq 1 24); do vm_running "$VM_NAME" || break; sleep 5; done
fi
vm_stop "$VM_NAME"
vm_tart clone "$VM_NAME" "$VM_CLEAN"
vm_claim "$VM_CLEAN"
vm_log "done: $VM_NAME prepared and stopped; $VM_CLEAN is its clean snapshot"