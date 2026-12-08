# Architecture

## v0.0.3 — Live multipage preview

Lustrine is one Cargo binary, not a multi-crate workspace. `src/main.rs` bootstraps GPUI Kit, applies the theme, configures the native window and composes the workspace. The application uses `gpui-kit` 0.11.0 and its compatible GPUI backend; do not introduce a second GPUI dependency. Standard controls use Kit components, including `TitleBar`, `Sidebar`, `SidebarToggleButton`, `Button`, `Textarea`, the split group, `Empty`, and `Alert`. The toggle is placed next to the left-hand sidebar.

The editable two-page `fixtures/realtime.tex` scratch source is in memory only. The user explicitly starts live typesetting and can pause or resume it. This executes trusted source without an OS sandbox. A Tokio worker maintains the exact rtex 0.0.9 JSON-line session and maps events to source revisions. Paragraph updates are applied atomically at anchored source locations and page changes arrive as deltas. The virtualized Kit page list supports scrolling and zoom; pages are volatile.

The native GPUI renderer handles exact fonts, supported color-stack operations, PNG/JPEG images at absolute local paths, scoped scales, and glyph extend/slant/expansion. PDF fallback uses an advertised snapshot when available, otherwise a bounded, converged rtex export for the exact current revision when content cannot be represented natively. This is a fallback, not primary PDF rasterization. The xcolor ambiguity case has been verified. Ghostscript is optional and may be selected with absolute `LUSTRINE_GS`.

There is no persistence, document export feature, or phase 2. Checkout-local rtex discovery remains supported. Benchmark figures are engine-only and do not measure end-to-end UI presentation.

## Module boundaries

Prefer clear module ownership before splitting into crates. Keep UI state local to its GPUI modules and keep engine process work off the UI thread. The engine adapter must match the pinned upstream protocol rather than an assumed or approximate schema. Keep unsupported or incomplete output visible through diagnostics; do not silently omit content. Do not introduce future storage, networking, or other dependencies before the release that needs them.

See [Rendering](rendering.md), [Performance](performance.md), and [Roadmap](roadmap.md) for current behavior and release boundaries.
