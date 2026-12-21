build:
    cargo build --workspace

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