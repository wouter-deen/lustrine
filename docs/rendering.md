# Rendering

## Current release: v0.0.1

Typeset rendering is **unavailable**. The workspace may show an explicitly unavailable preview, but it does not compile LaTeX, render a PDF, or paint typeset content. The plain-text scratch document is in memory only. There is no rendering pipeline or native-rendering boundary implemented yet.

## Planned: v0.0.2 and later

The planned primary path is rtex/LuaLaTeX output rendered directly through GPUI, not a PDF rasterized on each edit. Keep engine integration behind an adapter using verified upstream protocol definitions. Future work includes asynchronous process management, session and revision tracking, diagnostics and recovery; display-list decoding; exact font resources and glyph IDs; centralized conversion among TeX scaled points, physical points, GPUI logical pixels and device pixels; and a native renderer that preserves supplied glyph positions and typesetting geometry.

Later incremental-preview work is planned to cache page/paragraph data, validate revisions, replace affected layout rather than paint over stale content, and redraw through GPUI. Render visible pages and a nearby buffer where practical. PDF fallback may be added for unsupported content as a correctness path, not as the primary renderer. Do not silently omit unsupported operations. These are future design requirements, not current capabilities; verify APIs and upstream protocol before implementation.
