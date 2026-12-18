#!/usr/bin/env bash
# Stops $GARY_VM if running (only a VM created by these scripts).
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=vm/lib.sh
source "$(dirname "$0")/vm/lib.sh"

vm_stop "$VM_NAME"
vm_log "$VM_NAME stopped"