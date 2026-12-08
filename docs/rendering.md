# Rendering

## Current implementation: v0.0.2

**Typeset** compiles a snapshot of the editable scratch buffer. It starts with the built-in sample, and there is no file import or persistence. A Tokio worker runs the pinned rtex 0.0.9 JSON-lines protocol against real LuaLaTeX in a temporary directory. Shell escape is disabled and the subprocess environment is limited; LuaLaTeX can still access files as the current user. This is not a sandbox: only typeset trusted source.

The first page is drawn directly in GPUI. `ttf-parser` loads the referenced standalone OpenType/TrueType files by path and selects their glyph indices, without reshaping Unicode text. Coordinates are normalized from TeX scaled points at 96 logical px/in; the page fits inside the pane and GPUI handles device scaling. Glyph paths use nonzero winding (as in PDF) and fraction rules are painted as quads. Font outlines are reused within a page; no geometry or page cache survives a new typeset.

## Boundary and limitations

Black glyphs and rules in standard-origin pages are supported. rtex 0.0.9 assumes one-inch LuaTeX PDF origins, so Lustrine checks both at shipout and rejects nonstandard origins. It does not paint degraded pages or approximate unsupported drawing operations, font formats, or transformations. No PDF rendering is used in the app; the [reference PDF fixture](../fixtures/README.md) is only a comparison oracle. Incremental updates, zoom, multipage navigation, and PDF fallback remain out of scope. See [Development](development.md) for reproducible setup and [Performance](performance.md) for timing limits.
