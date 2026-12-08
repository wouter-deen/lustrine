# Lustrine

A native, local-first academic writing application in development. **v0.0.2** adds an explicit first-page LaTeX typesetting preview using rtex/LuaLaTeX and a direct GPUI renderer. It is an early, deliberately limited implementation: there is no persistence, PDF runtime, incremental typesetting, or zoom.

## Run

From the repository root on Apple Silicon macOS, with stable Rust, Cargo, Apple's Command Line Tools, rtex v0.0.9, and a compatible LuaLaTeX installation configured as described in [development setup](docs/development.md):

```sh
cargo run --locked
```

The editable sample is loaded in memory and is not saved. Click **Typeset** to preview page one, then edit the source and typeset again. **Only typeset LaTeX you trust:** shell escape is disabled and the source is compiled in a temporary directory, but LuaLaTeX is not sandboxed. The interface uses native GPUI Kit components around the direct page renderer.

See [development setup](docs/development.md) for building rtex and configuring TeX Live, [architecture](docs/architecture.md), [rendering](docs/rendering.md), [performance](docs/performance.md), and [release status](docs/status.md) for verification details and the manual review walkthrough.

[Roadmap](docs/roadmap.md) · [Changelog](CHANGELOG.md)
