#!/usr/bin/env bash
# Builds Gary.app (default: fast thin-LTO --soak; pass GARY_BUNDLE_ARGS= for full release),
# copies it into $GARY_VM preserving signatures, and verifies installation.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=vm/lib.sh
source "$(dirname "$0")/vm/lib.sh"

app="${GARY_APP:-}"
if [[ -z "$app" ]]; then
  # shellcheck disable=SC2086
  vm_run env IDENTITY="${IDENTITY:--}" "$VM_REPO/scripts/bundle.sh" ${GARY_BUNDLE_ARGS---soak}
  app="$VM_REPO/build/Gary.app"
fi
vm_dry || [[ -d "$app" ]] || vm_die "no app bundle at $app"

IP="$(vm_up)"
vm_ssh "$IP" "$VM_GUEST_GUARD; pkill -f '[G]ary.app/Contents/MacOS/' 2>/dev/null || true; sleep 0.5; rm -rf ~/Applications/Gary.app; mkdir -p ~/Applications ~/Library/Logs"
vm_put_tree "$IP" "$app" Applications
if [[ "$(basename "$app")" != Gary.app ]]; then
  vm_ssh "$IP" "mv ~/Applications/$(printf '%q' "$(basename "$app")") ~/Applications/Gary.app"
fi
vm_ssh "$IP" "$VM_GUEST_GUARD; xattr -dr com.apple.quarantine ~/Applications/Gary.app 2>/dev/null || true"
vm_log "installed Gary.app into $VM_NAME ($IP)"