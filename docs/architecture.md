# Architecture

## v0.0.1 — Foundation (current release)

Lustrine is one Cargo binary, not a multi-crate workspace. `src/main.rs` bootstraps GPUI Kit, applies the theme, configures the native window and composes the workspace. The dependency is pinned to `gpui-kit` 0.11.0, which selects the compatible GPUI snapshot (`gpui-pre` 0.3.14); do not introduce a second GPUI dependency. GPUI Kit's asset bundle provides the Lucide assets.

`src/theme.rs` owns Lustrine's semantic palette and maps it onto GPUI Kit's theme. The workspace owns the native desktop layout through Kit's `TitleBar` and resizable group. Its formatting toolbar is a foundation only and shows an availability notice instead of inert controls. The typeset preview and formatting functionality are explicitly unavailable; the scratch document is in-memory plain text only. There is no file persistence, LaTeX engine, or document rendering in this release.

## Planned boundaries

As the application grows, prefer clear module ownership before splitting into crates. Keep document/domain data independent of GPUI and the rendering engine; keep UI state in GPUI entities; communicate with future background work asynchronously. Do not block the UI thread on compilation or other expensive work, and do not add abstraction or crates ahead of demonstrated need.

The future native-rendering subsystem is not implemented in v0.0.1. Its planned boundary is an engine adapter, display-list/page data and a GPUI-native preview renderer. It must not be confused with the current unavailable preview. See [Rendering](rendering.md) and [Roadmap](roadmap.md).
