# Development

## macOS setup

The application targets Apple Silicon macOS. Install stable Rust (including `rustfmt` and `clippy`) and Apple's Command Line Tools if needed:

```sh
xcode-select --install
rustup toolchain install stable --component rustfmt --component clippy
```

Build the pinned rtex release from the repository root. Keep it outside Cargo's `target/` directory so `cargo clean` cannot remove the engine:

```sh
git clone --depth 1 --branch v0.0.9 https://github.com/HenryXiaoYang/realtime-tex.git .lustrine-tools/realtime-tex
cargo build --manifest-path .lustrine-tools/realtime-tex/Cargo.toml --release --locked -p rtex-cli
```

Lustrine finds this checkout's engine even if a launcher uses a custom build directory or doesn't inherit your shell environment. It also recognizes the older `target/realtime-tex` development layout and a staged `rtex/bin/rtex` plus `rtex/share/rtex/tex` inside `.lustrine-tools`. Install MacTeX/TeX Live with LuaLaTeX, `geometry`, `fontspec`, `unicode-math`, and Latin Modern fonts, then run:

```sh
.lustrine-tools/realtime-tex/target/release/rtex doctor
cargo run --locked
```

If you run outside the build checkout and its local engine isn't available, put rtex on `PATH` or set `LUSTRINE_RTEX` to its absolute path. Resolution order is `LUSTRINE_RTEX`, checkout-local engine, then `PATH`. For LuaLaTeX, set `RTEX_TEXLIVE_BIN` to select a specific TeX Live binary directory. If this is unset, Lustrine uses `PATH` and falls back to MacTeX's `/Library/TeX/texbin` on macOS. Set `RTEX_TEXDIR` only to locate **rtex's** `tex/` support files if needed. Optional Ghostscript use in PDF fallback can be selected with `LUSTRINE_GS`, which must be an absolute executable path.

### LuaTeX font cache

The first run for a TeX installation can take several seconds while LuaTeX indexes fonts. Lustrine reuses only `TEXMFCACHE` under `.lustrine-tools/cache/`, separately for each resolved TeX installation; the scratch project, `TMPDIR`, and `TEXMFVAR` remain temporary and private to each session. Set `LUSTRINE_TEX_CACHE=off` to diagnose a cache issue or measure a genuinely cold run. Lustrine does not modify MacTeX's configuration.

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
cargo test --locked -- --ignored --skip real_rtex_typing_pipeline --test-threads=2
```

The ignored integration tests require the external engine setup above. Run the [timing benchmark](performance.md) separately, without competing tests, when comparing results. Use [the manual review walkthrough](status.md) to inspect the running window. Record actual check results and platform limitations in [Status](status.md); passing automation does not approve the next release.
