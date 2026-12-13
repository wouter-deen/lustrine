# Decisions

## Keep one native desktop binary

Use GPUI Kit's components for standard UI, including the sidebar, window chrome, split panels, the native code editor, and notices. Use a custom canvas for positioned preview painting, not for the writing editor. Follow system appearance at launch and when it changes, with a neutral palette applied to Kit's theme. Keep the document model independent of GPUI so generation, validation and editing can be tested without a window.

## Keep the portable document separate from local state

Keep the single portable, versioned JSON `.lus` project format at schema v2; generated TeX and rendered pages are derived output, not separate project files. Existing semantic content projects into the LaTeX editor view but is not rewritten merely by opening or saving an untouched project. On source edit, persist the edited body using the existing RawLatex blocks; section titles remain escaped. v0.2 reads project v0/v1 and recovery v1, leaves the existing SQLite database unchanged, and continues supporting existing `.lustrine` paths. Use SQLite for machine-local project history and separate atomic snapshots for recovery. Recovery is not a named save: opening a snapshot produces an unnamed copy so it cannot silently replace the original. Require a new path for first save, Save As, and export rather than interpreting a picker selection as permission to overwrite.

## Keep typesetting explicit and export independent

Use the pinned rtex 0.0.9 subprocess protocol rather than linking its unstable Rust API. The Phase 1 first-page snapshot established native glyph placement against a reference PDF; v0.0.3 added persistent live updates and a bounded PDF fallback for unsupported content. Exact outlines avoid reshaping already-positioned TeX glyphs. In Phase 2, generated source feeds that preview, while explicit PDF export invokes standalone LuaLaTeX rather than publishing a preview snapshot.

Opening, importing, or recovering a project asks for in-memory confirmation immediately and runs its TeX only after confirmation. PDF export asks independently every time. No typesetting starts on the launch screen. App-generated blank projects and the explicitly opened sample are trusted and start live preview when opened. Shell-escape restrictions and temporary directories do not constitute a sandbox.

## Edit the selected section as LaTeX

Use one native GPUI Kit code editor with line numbers. Its source is precisely the immediate body of the selected section: not the section title, nested children, or siblings. The document root is the leading content before the first section. Type LaTeX directly; do not interpose block cards, a block-type dropdown, or slash commands. Keep the nested section tree and its add-section, add-subsection, and add-subsubsection actions in the sidebar. Creating a section focuses a separate one-line name field; Enter moves focus to the new source. Keep Details. Present recents and recovery on the Projects screen, reachable from the editor title bar without closing the current document. Preview and export continue operating on the whole document, with their existing trust prompts.

## Pin GPUI Kit 0.11.0 for stable Rust

On Rust 1.99.0, Kit 0.13.0's default GPUI snapshot fails on the unstable `trim_prefix_suffix` API. Kit 0.12.0 pins GPUI 0.3.15, whose macro source has the same call. The attempted Fast configuration in Kit 0.13.0 failed on unstable `drop_guard` as well. Kit 0.11.0 pins GPUI 0.3.14, builds on stable, and supports runtime compilation of Metal shaders. Do not patch GPUI or introduce a second backend. Reassess the pin when a newer release builds on stable and the renderer can be tested against it.

## Licensing

GPUI Kit and the GPUI snapshot are Apache-2.0; the bundled Lucide artwork includes ISC and MIT licensing. rtex is MIT and is built separately; the reference helper invokes separately installed Ghostscript, not an app dependency. Review bundled notices and the complete dependency graph before distributing builds. No final Lustrine license has been selected.
