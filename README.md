# Lustrine

A native, local-first academic writing application in development. **v0.0.3** adds a live, multipage LaTeX preview using rtex 0.0.9 and a direct GPUI renderer. Pages are volatile: there is no persistence or document export.

## Run

From the repository root on Apple Silicon macOS, with stable Rust, Cargo, Apple's Command Line Tools, rtex v0.0.9, and a compatible LuaLaTeX installation configured as described in [development setup](docs/development.md):

```sh
cargo run --locked
```

The editable two-page scratch document (`fixtures/realtime.tex`) is loaded in memory and is not saved. Click **Start live** to begin typesetting, and pause or resume live updates as needed. Only start live typesetting for source you trust: the compiler is not sandboxed. The interface uses native GPUI Kit components, including a virtualized page list, with scrolling and zoom.

See [development setup](docs/development.md) for building rtex and configuring TeX Live, [architecture](docs/architecture.md), [rendering](docs/rendering.md), [performance](docs/performance.md), and [release status](docs/status.md) for verification details and the manual review walkthrough.

[Roadmap](docs/roadmap.md) · [Changelog](CHANGELOG.md) · [App icon assets](logos/README.md)
