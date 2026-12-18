#!/usr/bin/env bash
# Resets $GARY_VM back to $GARY_VM-clean via APFS CoW clone (~2 seconds).
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=vm/lib.sh
source "$(dirname "$0")/vm/lib.sh"

vm_require_owned "$VM_CLEAN"
if ! vm_dry && ! { vm_exists "$VM_CLEAN" && vm_owned "$VM_CLEAN"; }; then
  vm_die "no clean snapshot $VM_CLEAN: run scripts/vm-setup.sh first"
fi
vm_delete "$VM_NAME"
vm_tart clone "$VM_CLEAN" "$VM_NAME"
vm_claim "$VM_NAME"
vm_log "$VM_NAME reset from $VM_CLEAN"