# Architecture

## v0.0.2 — First typesetting preview

Lustrine is one Cargo binary, not a multi-crate workspace. `src/main.rs` bootstraps GPUI Kit, applies the theme, configures the native window and composes the workspace. The application uses `gpui-kit` 0.11.0 and its compatible GPUI backend; do not introduce a second GPUI dependency. Standard controls use Kit components, including `TitleBar`, `Sidebar`, `SidebarToggleButton`, `Button`, `Textarea`, the split group, `Empty`, and `Alert`. The toggle is placed next to the left-hand sidebar.

The sample source is populated in memory and is not persisted. Typesetting is explicit and compiles a snapshot of the editable scratch source into a temporary project. Trust is required: this is not an OS sandbox. A Tokio worker communicates with the exact rtex 0.0.9 JSON-line protocol and receives genuine LuaLaTeX output. The current pipeline renders only the first page directly in GPUI. `ttf-parser` reads standalone OpenType and TrueType faces for positioned glyph paths; rule quads and a paper background are drawn by the native renderer. Unsupported operations and fonts, and degraded output, are diagnosed rather than displayed as though complete.

There is no PDF runtime, persistence, incremental typesetting, zoom, cross-run page cache, or performance benchmark suite. The UI's reported rtex wall time is engine timing, not end-to-end latency.

## Module boundaries

Prefer clear module ownership before splitting into crates. Keep UI state local to its GPUI modules and keep engine process work off the UI thread. The engine adapter must match the pinned upstream protocol rather than an assumed or approximate schema. Keep unsupported or incomplete output visible through diagnostics; do not silently omit content. Do not introduce future storage, networking, or other dependencies before the release that needs them.

See [Rendering](rendering.md), [Performance](performance.md), and [Roadmap](roadmap.md) for current behavior and release boundaries.
