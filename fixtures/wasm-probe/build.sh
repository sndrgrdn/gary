#!/usr/bin/env bash
set -euo pipefail

script_dir=$(cd "$(dirname "$0")" && pwd)
repo_root=$(cd "$script_dir/../.." && pwd)

cargo build \
  --manifest-path "$script_dir/Cargo.toml" \
  --target wasm32-wasip2 \
  --release

built="$script_dir/target/wasm32-wasip2/release/gary_wasm_probe.wasm"
dest="$script_dir/probe.wasm"
cp "$built" "$dest"

ls -lh "$dest"
echo "updated ${dest#"$repo_root"/}"
