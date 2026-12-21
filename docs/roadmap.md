# Roadmap

The operator approved **v0.0.3 — Real-time Preview**, authorized **Phase 2** for **v0.1.0 — Document Foundation**, and authorized **Phase 3** for **v0.2.0 — Writing Experience**. The operator separately authorized the **v0.4.0 — References** checklist against the current writing baseline. This does not open **v0.3.0 — Mathematics and styling** or **v0.5.0 — Academic Alpha**. Stop at the References review boundary.

## v0.2.0 — Writing Experience (current baseline)

Phase 3 provides one native GPUI Kit code editor with line numbers. It shows the immediate body of the selected section as LaTeX, excluding that section's title, children, and siblings; the root source is the leading content before the first section. Users type LaTeX directly, without block cards, block-type dropdowns, or slash commands. A nested sidebar provides the section tree and actions to add a section, subsection, or subsubsection. A new item is named in a separate one-line field; Enter focuses its source. The left sidebar keeps the Outline below the project name, full-text search, and five navigation rows. Editor shows the Source/Preview split; References, Assets, Document Settings, and Packages each take over the main area. Compact mode retains navigation, search, and project actions. The app starts on Projects, with New/Open/Import, recents, recovery drafts, and an optional sample. The project-name menu gives access to Projects, Save, Export and document details for the author and custom preamble. Section titles are editable in place; the source toolbar and context menu offer citation insertion. The app follows system appearance at launch and on change with cool near-white surfaces in light mode and a shared translucent highlight for selected sidebar items.

The single portable `.lus` schema v2 continues. Existing semantic content projects into the LaTeX view without rewriting until that source is edited; edits use existing RawLatex blocks and section titles remain escaped, preserving untouched projects. Preview and export continue to operate on the whole document. Opening a saved project starts preview immediately; imports, recovery, and PDF export retain trust prompts. Existing `.lustrine` paths, recovery, and SQLite behavior remain supported. Advanced equation workflows, templates, view modes, and human-readable diagnostics remain at the v0.3.0 gate. Use the [v0.2.0 review walkthrough](development.md#v020-review-walkthrough) and [development checks](development.md#checks); actual verification belongs in [Status](status.md).

The operator also approved the **Packages** page as a scoped follow-up. Its Browse view discovers and installs packages through the selected TeX Live distribution; its Enabled view manages optional packages and provides visual settings for a curated set of packages. The new-project default packages stay enabled. This does not open the rest of the v0.3.0 gate. See the [Packages walkthrough](development.md#packages-walkthrough).

The operator approved **fine-grained page layout and numeric body size** as another scoped follow-up: presets, independent paper size and orientation, individual or linked margins, and an advanced margin-note width. This does not open the broader v0.3.0 styling work. See [Document settings](development.md#document-settings).

**LaTeX project import** is another scoped v0.2.0 follow-up. Import a folder or ZIP as an unsaved project with a native outline for recognized LaTeX section headings and bundled companion files. Save prompts for a `.lus` destination, and preview and PDF export retain trust prompts. See the [import walkthrough](development.md#importing-a-latex-project).

**Editor syntax highlighting** is another scoped follow-up at this boundary. The source editor highlights LaTeX commands, brace groups, comments, math delimiters, and section titles with the Kit theme's syntax colors in both appearances, through gpui-kit's `syntect` backend; the section-name field, document details, and other inputs stay plain. This does not open the rest of the v0.3.0 gate.

**Preview reverse search** is another scoped follow-up at this boundary. Double-clicking a word in a natively rendered preview page opens the owning section in the source editor and places the cursor at the end of that word, through rtex's `units` and `spans` queries, the display list's glyph character codes, and the generated-source block mapping. PDF-fallback pages, `\input`-ed files, and generated furniture outside the blocks do not jump. See the [reverse search walkthrough](development.md#preview-reverse-search). This does not open the rest of the v0.3.0 gate.

**Persistent preview cache** is another scoped follow-up at this boundary. After each published fully-native layout of the latest source revision, the worker stores the per-page display lists content-addressed under the app data directory, with referenced fonts and images copied into a shared asset store; reopening an unchanged project re-decodes them into native pages immediately (page one first) while the live session recompiles, and cached frames always yield to live frames. Cache reads and writes are best-effort and never change trust prompts. This does not open the rest of the v0.3.0 gate.

### v0.2.0 exit criteria

- One native GPUI Kit code editor with line numbers shows only the selected section's immediate body as LaTeX; root selection shows leading content before the first section.
- The nested sidebar adds section/subsection/subsubsection entries. Creation focuses a separate one-line name field, and Enter focuses the new source. The expanded sidebar keeps the outline visible on every page, and selecting a row or search result returns to Editor. Returning from a management page preserves the current section and split width unless a different section is selected. Navigation stays visible as icons when collapsed. New/Open stay in the File menu and are also on Projects. The sidebar project-name menu opens recents and recovery without closing the current document.
- The app follows system appearance at launch and on change with an adaptive Kit palette and a shared gray selection highlight; Details remains available.
- Existing semantic projects display as projected LaTeX and are not rewritten until source edit. Edited source persists through existing RawLatex blocks, section titles remain escaped, and untouched projects remain preserved.
- The single `.lus` schema v2 remains portable; v0/v1 project and v1 recovery reads, v2 writes, legacy `.lustrine` paths, recovery behavior, and unchanged SQLite remain supported.
- Whole-document preview starts on saved-project open. Imports and recovery confirm before previewing, and PDF export confirms independently.

Passing checks does not approve v0.3.0.

## v0.4.0 — References (separately authorized)

Review paste-to-library lookup for DOI, publisher, and news links; dragging a reference into the editor; device-local and document-owned BibTeX; manual entry; duplicate handling; the citation picker; and style and bibliography output. The [References walkthrough](development.md#references-walkthrough) covers both native and imported projects. This milestone does not add broader styling or academic authoring features.

**Assets** is a separately requested follow-up at this boundary. It manages embedded non-BibTeX files alongside References, including folder and ZIP imports, with list and grid views. See the [Assets walkthrough](development.md#assets-walkthrough). This does not open the broader Academic Alpha release.

## v0.1.0 — Document Foundation (completed; Phase 2 history)

Phase 2 replaced the scratch buffer with a structured document model testable independently of GPUI. Its scope included stable document and block IDs, metadata and settings, basic block editing with transactions, undo/redo and revisions, and deterministic LaTeX with a managed preamble, package requirements and source mapping. It also covered versioned portable projects, SQLite recents and migrations, New/Open/Save/Save As, atomic saves, separate autosaved recovery drafts and basic LaTeX/PDF export. Temporary compilation files stayed separate from the user's project.

### Phase 2 exit criteria (historical)

- A structured document survives save, close and reopen without semantic data loss, including when a copy is opened from another directory.
- Undo and redo work across multiple editing operations.
- Generated LaTeX compiles, and structured edits appear in the native live preview.
- Project schema migrations are tested, failed saves leave the previous valid document recoverable, and a recovery draft opens without overwriting the original.
- Export produces usable standard LaTeX source and a compiled PDF.
- Rapid document switching does not apply stale preview events to the wrong document.

See the [historical Phase 2 review walkthrough](development.md#phase-2-review-walkthrough).

## v0.0.3 — Real-time Preview (approved)

Phase 1 added persistent LuaLaTeX sessions, revision-aware paragraph replacement, page deltas, scroll and zoom, supported color and images, and optional PDF fallback for the in-memory scratch fixture. See the [v0.0.3 changelog](../CHANGELOG.md#003--live-multipage-preview) and [historical benchmarks](performance.md).

## v0.0.2 — First Typesetting

Verify genuine rtex/LuaLaTeX output, decoded into exact OpenType/TrueType glyph outlines and rules drawn directly by GPUI. Include an editable LaTeX fixture, diagnostics and a reference PDF comparison. The preview is explicit, first-page-only, and limited to trusted source. Keep the sidebar toggle on the left with the sidebar.

## Prior release

**v0.0.1 — Foundation:** native window, semantic dark theme, resizable workspace and temporary scratch input.

## Subsequent planned releases

- **v0.3.0 — Mathematics and styling:** advanced equation workflows, templates, document settings, light theme, editor/split/preview view modes, and human-readable diagnostics.

- **v0.5.0 — Academic Alpha:** figures, tables, cross-references, academic templates, integrated reliability and performance work.

These are planned milestones, not current-release features or commitments. Do not start either without separate authorization. See [Architecture](architecture.md), [Rendering](rendering.md) and [Performance](performance.md).
