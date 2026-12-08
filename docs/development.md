# Development

## macOS setup

Foundation targets Apple Silicon macOS. Install the stable Rust toolchain (including `rustfmt` and `clippy`) and Apple Command Line Tools if needed:

```sh
xcode-select --install
rustup toolchain install stable --component rustfmt --component clippy
```

GPUI Kit uses runtime Metal shaders on macOS, so the Foundation build does not require the separate `metal` command-line compiler. Cargo downloads dependencies on the first build. There is no Foundation requirement for TeX Live, rtex, Node.js or a database.

## Checks

From the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
cargo run --locked
```

Use [the manual review walkthrough](status.md) to inspect the running window. Record checks and platform limitations in [Status](status.md); passing automation does not approve the next release.
