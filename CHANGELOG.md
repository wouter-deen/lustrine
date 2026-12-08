# Changelog

## 0.0.3 — Live multipage preview

- Performance follow-up: reuse LuaTeX’s font cache across sessions and exact glyph outlines within a session, decode each accepted patch once, and coalesce fallback layout requests. The Latin Modern sample now uses rtex’s recommended Basic shaping.

- Added explicit **Start live** and pause/resume controls for trusted source (LuaLaTeX is not sandboxed), using the editable two-page `fixtures/realtime.tex` scratch document. Pages remain volatile and are not saved.
- Integrated persistent rtex 0.0.9 JSON-line sessions through Tokio, with source-revision mapping, atomic anchored paragraph replacement, and page deltas. Added a Kit virtual page list with scrolling and zoom.
- Expanded native rendering for exact fonts, supported color-stack operations, PNG/JPEG images from absolute local paths, scoped scales, and glyph extend/slant/expansion.
- Added PDF fallback for advertised snapshots or bounded, converged rtex export when the exact current revision uses unsupported content. Verified real xcolor ambiguity is handled; optional Ghostscript can be selected with absolute `LUSTRINE_GS`. PDF is not the primary rasterization path.
- Checkout-local rtex discovery remains supported. Engine benchmark evidence is scoped to the engine route and is not end-to-end preview latency.
- No persistence, document export feature, or phase 2 is included.

## 0.0.1 — Foundation

- Added a native dark-mode workspace with window chrome, a collapsible document sidebar and an editor/preview split that can be resized by dragging its divider.
- Added a temporary plain-text draft and a formatting toolbar foundation. Draft contents are not saved; formatting and preview typesetting were unavailable.
- Pinned a stable-Rust-compatible GPUI Kit stack and documented the build, release boundaries and review walkthrough.
