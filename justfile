# Show available recipes
[private]
default:
    @just --list

# Check and print workspace dependency boundaries
graph:
    cargo relega graph

# Regenerate Bot API types, method_info, update_info, and client requests from codegen/telegram/api.json
codegen:
    cargo relega codegen

# Fail if generated Bot API code has drifted from codegen/telegram/api.json
codegen-check:
    cargo relega codegen --check

# Verify Bot API version agrees across spec, generated tables, and README
api-check:
    cargo relega api-check

# Run pure-Rust static style, totality, and CI invariant checks
style:
    cargo relega style

# Static checks CI runs
lint:
    cargo relega lint

# Format everything
fmt:
    cargo fmt --all

# Run the workspace test suite (including doctests)
test *args:
    cargo test --workspace --locked {{args}}

# Run the workspace tests under cargo-nextest (CI profile writes JUnit)
nextest *args:
    cargo nextest run --workspace --locked {{args}}
    cargo test --workspace --doc --locked

# Build workspace docs with warnings denied
doc:
    cargo relega doc

# Build the generated bilingual Astro + Starlight documentation site into target/book
book *args:
    cargo relega book {{args}}

# Serve the generated bilingual documentation site (EN + RU) locally with auto-rebuild
book-serve *args:
    cargo relega book --serve --open {{args}}

# Static checks, tests, and docs
check:
    cargo relega check
