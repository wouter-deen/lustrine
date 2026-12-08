# Decisions

## Keep one native desktop binary

Use GPUI Kit's components for standard UI, including sidebar and toggle, window chrome, split panels, textarea and notices. Use a custom canvas for positioned document painting, not for the basic block editor. Keep the document model independent of GPUI so generation, validation and editing history can be tested without a window.

## Keep the portable document separate from local state

Store semantic content and UUIDs in a single versioned JSON `.lus` file. Generated TeX and rendered pages are derived output, not project data. Use SQLite for machine-local project history and separate atomic snapshots for recovery. Recovery is not a named save: opening a snapshot produces an unnamed copy so it cannot silently replace the original. Require a new path for first save, Save As, and export rather than interpreting a picker selection as permission to overwrite.

## Keep typesetting explicit and export independent

Use the pinned rtex 0.0.9 subprocess protocol rather than linking its unstable Rust API. The Phase 1 first-page snapshot established native glyph placement against a reference PDF; v0.0.3 added persistent live updates and a bounded PDF fallback for unsupported content. Exact outlines avoid reshaping already-positioned TeX glyphs. In Phase 2, generated source feeds that preview, while explicit PDF export invokes standalone LuaLaTeX rather than publishing a preview snapshot.

Opening or recovering a project never runs its TeX. Starting preview for a new, opened, or recovered project requires in-memory confirmation; PDF export asks independently every time. The built-in sample still needs **Start live**, but is initially trusted. Shell-escape restrictions and temporary directories do not constitute a sandbox.

## Pin GPUI Kit 0.11.0 for stable Rust

On Rust 1.99.0, Kit 0.13.0's default GPUI snapshot fails on the unstable `trim_prefix_suffix` API. Kit 0.12.0 pins GPUI 0.3.15, whose macro source has the same call. The attempted Fast configuration in Kit 0.13.0 failed on unstable `drop_guard` as well. Kit 0.11.0 pins GPUI 0.3.14, builds on stable, and supports runtime compilation of Metal shaders. Do not patch GPUI or introduce a second backend. Reassess the pin when a newer release builds on stable and the renderer can be tested against it.

## Licensing

GPUI Kit and the GPUI snapshot are Apache-2.0; the bundled Lucide artwork includes ISC and MIT licensing. rtex is MIT and is built separately; the reference helper invokes separately installed Ghostscript, not an app dependency. Review bundled notices and the complete dependency graph before distributing builds. No final Lustrine license has been selected.
