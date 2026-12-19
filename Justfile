build:
    mise exec -- mbx build --workspace

# Formatting, code shape, clippy, and every test (mbx + cargo-nextest).
check *args:
    scripts/check {{args}}

# Every test across the workspace with all features via cargo-nextest + mbx.
test *args:
    mise exec -- mbx nextest run --locked --workspace --all-features {{args}}

# Run Tear property tests (nightly profile) and 500-run Tear model suite.
tear *args:
    PBT_PROFILE=nightly mise exec -- mbx nextest run --locked --workspace --all-features --profile soak
    mise exec -- mbx build -p gary-tear
    bunx --bun @anomaly/tear test --host target/debug/gary-tear --masks run --runs 500 {{args}}

# Inspect Mr. Boxington cache savings and last build critical path.
build-stats:
    mise exec -- mbx stats
    mise exec -- mbx analyze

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