# Rendering

## Current implementation: v0.0.3

**Start live** begins a persistent rtex 0.0.9 JSON-lines session for the editable two-page `fixtures/realtime.tex` scratch source; the user can pause and resume updates. Pages and edits are volatile, not saved. Only use trusted source: LuaLaTeX is not sandboxed. Tokio handles engine communication, source-revision mapping, atomic anchored paragraph replacement, and page deltas. Pages are displayed in a Kit virtual list with scrolling and zoom.

The primary page path draws native GPUI geometry. It supports exact fonts, supported color-stack operations, PNG/JPEG images from absolute local paths, scoped scales, and glyph extend/slant/expansion. PDF fallback uses an advertised snapshot, or bounded converged rtex export for the exact current revision if native rendering cannot represent its content. The verified xcolor ambiguity case is covered by this fallback. Optional Ghostscript is selected by absolute `LUSTRINE_GS`; PDF rasterization is not the primary path.

## Boundary and limitations

Unsupported or degraded native content is not silently presented as complete; the PDF fallback is bounded to an exact current revision. The [first-typesetting reference PDF fixture](../fixtures/README.md) remains a reproducible comparison oracle for native output. There is no persistence or document export feature. See [Development](development.md) for setup and [Performance](performance.md) for the scope of measured timings.
