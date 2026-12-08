# Changelog

## 0.0.2 — First typesetting preview

- Moved the sidebar toggle to the left and adopted Kit's sidebar controls and preview states.
- Added an editable in-memory sample and explicit **Typeset** action. The scratch buffer is compiled in a temporary directory for a first-page preview. Only use trusted LaTeX; the compiler is not sandboxed.
- Integrated exact rtex 0.0.9 JSON-line output through a Tokio worker and real LuaLaTeX compilation. The development build discovers checkout-local rtex and falls back to MacTeX's standard location without requiring shell exports.
- Added direct GPUI rendering of a paper background, positioned glyph paths parsed with `ttf-parser`, and rule quads. Standalone OpenType and TrueType faces are supported; the Latin Modern fixture has been verified.
- Unsupported operations, unsupported fonts, and degraded output are diagnosed instead of being presented as rendered content.
- No PDF runtime, persistence, incremental typesetting, zoom, render caching, or performance benchmarks are included. The displayed rtex wall time is not end-to-end preview latency.

## 0.0.1 — Foundation

- Added a native dark-mode workspace with window chrome, a collapsible document sidebar and an editor/preview split that can be resized by dragging its divider.
- Added a temporary plain-text draft and a formatting toolbar foundation. Draft contents are not saved; formatting and preview typesetting were unavailable.
- Pinned a stable-Rust-compatible GPUI Kit stack and documented the build, release boundaries and review walkthrough.
