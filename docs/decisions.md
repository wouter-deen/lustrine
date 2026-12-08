# Decisions

## Keep one native desktop binary

Use GPUI Kit's components for standard UI, including sidebar and toggle, window chrome, split panels, textarea, toolbar and notices. A document model or persistent file format is not needed for a scratch buffer. Only positioned document painting requires a custom canvas.

## Start with an explicit typeset snapshot

Use the rtex 0.0.9 subprocess protocol rather than linking its unstable Rust API. Validate first-page coordinates and exact font glyph indices before investing in incremental updates. Explicit typesetting avoids running LuaLaTeX while the user is still editing; an existing preview is marked stale after a source edit. Use exact outlines because normal GPUI text shaping could change glyph placement. Use a PDF only as an independent comparison oracle for this release.

## Pin GPUI Kit 0.11.0 for stable Rust

On Rust 1.99.0, Kit 0.13.0's default GPUI snapshot fails on the unstable `trim_prefix_suffix` API. Kit 0.12.0 pins GPUI 0.3.15, whose macro source has the same call. The attempted Fast configuration in Kit 0.13.0 failed on unstable `drop_guard` as well. Kit 0.11.0 pins GPUI 0.3.14, builds on stable, and supports runtime compilation of Metal shaders. Do not patch GPUI or introduce a second backend. Reassess the pin when a newer release builds on stable and the renderer can be tested against it.

## Licensing

GPUI Kit and the GPUI snapshot are Apache-2.0; the bundled Lucide artwork includes ISC and MIT licensing. rtex is MIT and is built separately; the reference helper invokes separately installed Ghostscript, not an app dependency. Review bundled notices and the complete dependency graph before distributing builds. No final Lustrine license has been selected.
