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

The executable is `target/realtime-tex/target/release/rtex`. Put it on `PATH` or set `LUSTRINE_RTEX` to its absolute path. Install TeX Live with LuaLaTeX, `geometry`, `fontspec`, `unicode-math`, and Latin Modern fonts. `RTEX_TEXLIVE_BIN` selects the TeX Live binary directory; use `RTEX_TEXDIR` only to locate **rtex's** `tex/` support files if needed. On the verified host, `lualatex` on `PATH` points to TeX Live 2022; these commands select TeX Live 2026 explicitly:

```sh
export LUSTRINE_RTEX="$PWD/target/realtime-tex/target/release/rtex"
export RTEX_TEXLIVE_BIN=/usr/local/texlive/2026/bin/universal-darwin
"$LUSTRINE_RTEX" doctor
cargo run --locked
```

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
