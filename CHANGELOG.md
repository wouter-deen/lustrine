# Changelog

## 0.2.0 — Writing Experience

- Double-click a word in the native preview to open the owning section in the source editor with the cursor at the end of that word, via rtex's `units` and `spans` queries, the glyph character codes in the display list, and the generated-source block mapping. PDF-fallback pages, `\input`-ed files, and generated content outside the editable blocks do not jump.
- The source editor highlights LaTeX syntax — commands, brace groups, `%` comments, math delimiters, and section titles — with the adaptive theme's syntax colors in both appearances, using GPUI Kit's syntect backend. The section-name field, document details, and other inputs stay plain.
- Imported sections now open at their first content line instead of leading blank lines: the editor drops empty or whitespace-only lines before the first content, while the stored source and generated LaTeX stay byte-exact until the section is edited.
- Kept the native preview responsive on large imported documents: glyph outlines now paint through GPUI's cached SVG sprite atlas instead of being rebuilt and re-binned as vector paths on every frame, and the GPUI crates stay optimized in dev builds. Dense pages repaint in milliseconds, so importing a large project no longer slows the whole application while LuaLaTeX compiles, and scrolling and typing stay smooth.

- Launch into **Projects** with New, Open, Import, recent projects, and recovery drafts. The built-in sample is opt-in. Browse from the editor and resume the current document without losing unsaved work.
- Refreshed the native light and dark workspace with clearer navigation, visible Save and Export controls, section context, and an improved preview surface.
- Added a native macOS frosted sidebar and context menus for project rows, sections, source, preview, references, and assets. Titles enter edit mode only when naming or renaming; citation insertion belongs to Source, and document details are in project actions and Document settings.
- Removed the app-wide toolbar, moved project actions into a unified sidebar, and softened selected states over a denser tint. Contextual actions use macOS menus with icons. Refined the References, Assets, Document settings, and Package Store panels.
- Gave the workspace a zinc palette and two rounded left corners over the sidebar material. Browse, Save and Export are in the project menu rather than separate buttons. Click the title itself to edit it. Preview has its own footer with a compile spinner and page count instead of engine timings.
- Keep eligible paragraphs in the native preview responsive when a typed glyph changes line height or the paragraph wraps. Keep the provisional result visible while the full layout runs.
- Let the first layout for a new paragraph finish during typing, and keep live updates working when a background layout finishes after typing resumes.
- Rounded the workspace edge and its divider together, standardized common field and button sizes, and replaced outer focus rings with focus borders. Moved enabled-package controls into **Packages**, beside the installed inventory and the TeX Live catalog.

- Replaced the block-card writing surface with one native GPUI Kit code editor with line numbers. The editor shows the immediate body of the selected section as LaTeX; the section title, children, and siblings are not part of that source. The root source is the leading document content before the first section.
- Added nested sidebar actions for sections, subsections, and subsubsections. A new item opens a separate one-line section-name field; Enter focuses its source. An always-visible icon rail switches between the section tree, document settings, and the Package Store. New/Open remain in the File menu. Details remains available for the author and custom preamble.
- Added the Package Store for searching and installing TeX Live packages. When the configured mirror is too new, the store tries the verified archive for the installed release. **Packages → Enabled** shows the built-in `geometry` package and per-document choices, which are undoable and saved in the project. **Manage installed…** offers one scrollable list of local packages without pagination. Packages offers visual options for supported packages.
- New blank projects use a Letter layout with centimeter margins and load `amsmath`, English `babel`, `csquotes`, `biblatex` in citation order, `graphicx`, and `hyperref` with blue link text. Existing projects keep their margins. Package configuration dialogs open without animation.
- Follow system appearance at launch and on appearance changes, using an adaptive Kit palette. Users type LaTeX directly; there are no block cards, block-type dropdown, or slash commands.
- Continued using the single portable `.lus` schema v2. Existing semantic content projects into LaTeX without rewriting it until the source is edited; edits use the existing RawLatex blocks, while section titles remain escaped. Untouched projects retain their prior content. Recovery and the existing `.lustrine` paths remain supported.
- Preview and export remain whole-document operations. The built-in sample and new blank projects start preview automatically. Opened and recovered projects still ask for preview trust, and PDF export always asks independently. Advanced equation workflows, templates, view modes, and human-readable diagnostics remain deferred to v0.3.0; LuaLaTeX is not sandboxed.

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
