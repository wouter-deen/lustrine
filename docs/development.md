# Development

## macOS setup

The application targets Apple Silicon macOS. Install stable Rust (including `rustfmt` and `clippy`) and Apple's Command Line Tools if needed:

```sh
xcode-select --install
rustup toolchain install stable --component rustfmt --component clippy
```

Build the exact supported rtex release from the repository root. This checks out tag `v0.0.9` into `target/realtime-tex` and builds the locked CLI in release mode:

```sh
git clone --depth 1 --branch v0.0.9 https://github.com/HenryXiaoYang/realtime-tex.git target/realtime-tex
cargo build --manifest-path target/realtime-tex/Cargo.toml --release --locked -p rtex-cli
```

Lustrine finds `target/realtime-tex/target/release/rtex` automatically when launched as a development build from the default Cargo `target/` directory, even if your launcher does not inherit your shell environment. Install MacTeX/TeX Live with LuaLaTeX, `geometry`, `fontspec`, `unicode-math`, and Latin Modern fonts, then run:

```sh
target/realtime-tex/target/release/rtex doctor
cargo run --locked
```

If you relocate the Lustrine binary or use a custom Cargo target directory, put rtex on `PATH` or set `LUSTRINE_RTEX` to its absolute path. Resolution order is `LUSTRINE_RTEX`, checkout-local engine, then `PATH`. For LuaLaTeX, set `RTEX_TEXLIVE_BIN` to select a specific TeX Live binary directory. If this is unset, Lustrine uses `PATH` and falls back to MacTeX's `/Library/TeX/texbin` on macOS. Set `RTEX_TEXDIR` only to locate **rtex's** `tex/` support files if needed.

## Checks

From the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
cargo run --locked
```

With rtex and TeX Live configured, run the ignored integration tests as well:

```sh
cargo test --locked -- --ignored
```

The ignored integration tests require the external engine setup above. Use [the manual review walkthrough](status.md) to inspect the running window. Record actual check results and platform limitations in [Status](status.md); passing automation does not approve the next release.
