build:
    cargo build --workspace

# Build build/Gary.app (default: --soak).
bundle *args='--soak':
    scripts/bundle.sh {{args}}

# Build and atomically deploy Gary.app to ~/Applications/Gary.app, then restart login item.
deploy *args='--soak':
    #!/usr/bin/env bash
    set -euo pipefail
    scripts/bundle.sh {{args}}
    app="$HOME/Applications/Gary.app"
    mkdir -p "$HOME/Applications"
    rm -rf "$app.new" "$app.old"
    ditto build/Gary.app "$app.new"
    codesign --verify --deep --strict "$app.new"
    if [ -x "$HOME/.local/bin/gary" ]; then
        "$HOME/.local/bin/gary" login off >/dev/null 2>&1 || true
    fi
    if [ -d "$app" ]; then mv "$app" "$app.old"; fi
    mv "$app.new" "$app"
    rm -rf "$app.old"
    codesign --verify --deep --strict "$app"
    mkdir -p "$HOME/.local/bin"
    ln -sfn "$app/Contents/MacOS/gary" "$HOME/.local/bin/gary"
    "$HOME/.local/bin/gary" login on
    for _ in $(seq 1 30); do
        if "$HOME/.local/bin/gary" ping >/dev/null 2>&1; then break; fi
        sleep 0.2
    done
    "$HOME/.local/bin/gary" ping

# Format all workspace crates.
fmt *args:
    cargo fmt --all {{args}}

# Refresh Cargo.lock after editing manifests.
lock:
    cargo metadata --format-version 1 >/dev/null

# Formatting, code shape, clippy, and every test.
check *args:
    scripts/check {{args}}

# Every test across the workspace with all features.
test *args:
    cargo nextest run --locked --workspace --all-features {{args}}

# Run one specific Tear model (e.g. `just tear-model gary-wm`).
tear-model model *args:
    cargo build -p gary-tear
    bunx --bun @anomaly/tear test --host target/debug/gary-tear --test {{model}} --masks run --runs 200 {{args}}

# Run Tear property tests (nightly profile) and 500-run Tear model suite.
tear *args:
    PBT_PROFILE=nightly cargo nextest run --locked --workspace --all-features
    cargo build -p gary-tear
    bunx --bun @anomaly/tear test --host target/debug/gary-tear --masks run --runs 500 {{args}}

# Build, sign, notarize, and package a release archive under dist/.
package version:
    scripts/package-release.sh {{version}}

# Package, publish a GitHub release, and update the Homebrew tap.
release version:
    scripts/release.sh {{version}}

# Inspect Mr. Boxington cache savings and last build critical path.
build-stats:
    mbx stats
    mbx analyze

# Live macOS 27 Tart VM verification harness (never touches the desk Mac).
vm-setup:
    scripts/vm-setup.sh

vm-install:
    scripts/vm-install.sh

vm-check *args:
    scripts/vm-check.sh {{args}}

vm-reset:
    scripts/vm-reset.sh

vm-stop:
    scripts/vm-stop.sh