# Changelog

## 0.2.0 — Writing Experience

- Use Kit’s default appearance and code editor with line numbers. Fit cards to wrapped content up to the internal-scroll limit, and keep the document scrollbar fixed to the editor pane.
- Navigate the sidebar’s document tree and add a section, subsection, or subsubsection as a child of the selected entry.

- Presented every semantic block in its own native GPUI Kit Editor card, stacked in document order with an always-visible type label or list marker. Cards support paragraphs, three heading levels, bullet and numbered list items, and inline bold, italic, and code marks. Added a block-type dropdown, **Block** menu, slash commands, document outline, and block reordering; long blocks are limited to 20 display rows and scroll internally.
- Added one shared semantic projection for block-boundary navigation, keyboard selection (Shift+arrows and select-all), plain-text paste/copy, and common grouped bounded undo/redo. Mouse dragging selects within a card; use the keyboard to select across cards. Rich-text clipboard interoperability is not promised.
- Kept document metadata and existing display-equation and raw-LaTeX blocks. Project files now write schema v2 and read v0/v1 projects; recovery reads v1 snapshots and writes v2. Existing `.lustrine` paths and the SQLite database remain unchanged.
- Advanced equation workflows, templates, themes, view modes, and human-readable diagnostics remain deferred to v0.3.0. Preview trust confirmation and the independent PDF-export warning remain in place; LuaLaTeX is not sandboxed.

[v0.2.0 review walkthrough](docs/development.md#v020-review-walkthrough) · [Release boundary](docs/roadmap.md#v020--writing-experience-current-release)

## 0.1.0 — Document Foundation (Phase 2 history)

- Replaced the scratch buffer with a basic block editor for paragraphs, headings, display equations, and raw LaTeX. Added title, author, preamble, two page presets, font size, and document-level undo/redo; rich-text editing was not in Phase 2.
- Added stable document and block IDs, deterministic LuaLaTeX generation, and block-to-source byte ranges. The unsaved two-page **Editing in place** sample now drives the native live preview.
- Added New, Open, Save, and Save As for portable, versioned, single-file `.lus` projects with atomic saves. Existing `.lustrine` files still open and save in place. Recent projects use a migrated local SQLite database. Autosave writes separate recovery snapshots; recovering opens an unsaved copy instead of replacing the original.
- Added standard `.tex` export and independent two-pass LuaLaTeX PDF export. Neither export overwrites an existing destination. New, opened, and recovered documents ask before starting preview; every PDF export warns. LuaLaTeX remains unsandboxed.

[Historical Phase 2 review walkthrough](docs/development.md#phase-2-review-walkthrough) · [Phase 2 release record](docs/roadmap.md#v010--document-foundation-completed-phase-2-history)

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
