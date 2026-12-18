#!/usr/bin/env bash
# Runs Gary's live macOS 27 verification checklist inside $GARY_VM (default gary27) and pulls back
# the JSON report, logs, and Retina PNG screenshots to tmp/vm/reports/<timestamp>/.
#
#   scripts/vm-check.sh [steps]            # default 1-11, or e.g. 1,3-6
#   GARY_VM_RESET=1 scripts/vm-check.sh    # reset from gary27-clean first
#   GARY_SKIP_INSTALL=1 scripts/vm-check.sh
set -uo pipefail
# shellcheck source-path=SCRIPTDIR source=vm/lib.sh
source "$(dirname "$0")/vm/lib.sh"

steps="${1:-1-11}"
[[ "$steps" =~ ^[0-9,-]+$ ]] || vm_die "steps must be numbers, commas, or ranges: $steps"

if [[ "${GARY_VM_RESET:-0}" == 1 ]]; then "$VM_REPO/scripts/vm-reset.sh" || exit 1; fi
if [[ "${GARY_SKIP_INSTALL:-0}" != 1 ]]; then "$VM_REPO/scripts/vm-install.sh" || vm_log "install failed; continuing"; fi
IP="$(vm_up)" || exit 1

vm_put "$IP" gary-vm "$VM_REPO/scripts/vm/check.py"
vm_put "$IP" gary-vm/tools "$VM_REPO"/scripts/vm/tools/*.swift

vm_ssh "$IP" "$VM_GUEST_GUARD; python3 -u ~/gary-vm/check.py --app ~/Applications/Gary.app --steps $steps --out /tmp/gary-vm-out"
status=$?

stamp="$(vm_timestamp)"
dest="$VM_STATE/reports/$VM_NAME-$stamp"
vm_run mkdir -p "$dest"
if ! vm_dry; then
  scp -rq "${VM_SSH_OPTS[@]}" "$VM_USER@$IP:/tmp/gary-vm-out/*" "$dest/" 2>/dev/null || true
else
  vm_show scp -rq "${VM_SSH_OPTS[@]}" "$VM_USER@$IP:/tmp/gary-vm-out/*" "$dest/"
fi
vm_log "artifacts: tmp/vm/reports/$VM_NAME-$stamp/ (exit $status)"
exit "$status"