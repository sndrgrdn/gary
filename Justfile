build:
    cargo build --workspace

# Formatting, code shape, clippy and every test.
check *args:
    scripts/check {{args}}

# Every test across the workspace with all features.
test *args:
    cargo test --workspace --all-features {{args}}

# The property suite at 50,000 cases per property.
soak *args:
    HEGEL_DEFAULT_PROFILE=soak cargo test --workspace --all-features --release {{args}}