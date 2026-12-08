# Roadmap

The operator approved **v0.0.3 — Real-time Preview**, authorized **Phase 2** for **v0.1.0 — Document Foundation**, and has authorized **Phase 3** for **v0.2.0 — Writing Experience**. Stop at the v0.2.0 review boundary. Do not begin **v0.3.0 — Mathematics and styling** without explicit operator approval.

## v0.2.0 — Writing Experience (current release)

Phase 3 presents every semantic block in its own native GPUI Kit Editor card, stacked in document order with an always-visible type label or list marker. Long blocks are bounded to 20 display rows and scroll internally. The scope includes paragraphs, headings, ordered and unordered lists, inline bold/italic/code, Unicode editing, toolbar and slash commands, a document outline, block insertion/deletion/reordering, contextual shortcuts, and common grouped undo/redo. One shared semantic projection supports boundary navigation, keyboard selection with Shift+arrows and select-all, and plain-text paste/copy. Mouse dragging selects within a card; use the keyboard to select across cards. Rich-text clipboard interchange is not supported. The existing Details metadata/settings, display-equation and raw-LaTeX blocks, native project save/recovery, and live preview remain available. Projects write schema v2 while reading v0/v1; recovery reads v1 snapshots; the SQLite database is unchanged. Existing `.lustrine` names remain supported.

Rich-text interchange with other applications is not promised. Advanced equation workflows, templates, themes, view modes, and human-readable diagnostics are outside v0.2.0 and remain at the v0.3.0 gate. Use the [v0.2.0 review walkthrough](development.md#v020-review-walkthrough) and [development checks](development.md#checks); actual verification belongs in [Status](status.md).

### v0.2.0 exit criteria

- Every semantic block appears in its own native GPUI Kit Editor card, stacked in document order with a persistent type label or list marker; long cards are limited to 20 display rows with internal scrolling.
- The shared semantic projection supports block-boundary navigation, Shift+arrows and select-all keyboard selection, plain-text paste/copy, and common grouped undo/redo. Mouse dragging selects within a card; use the keyboard to select across cards.
- Toolbar type changes, **Block** actions, slash command Up/Down/Enter/Escape, Cmd+B/I, Cmd+Shift+C, and Option+Shift+Up/Down behave consistently with the document model.
- Formatting, lists, and bounded undo remain coherent. The sidebar tree follows heading levels and adds sections, subsections, and subsubsections under the selected parent. Stock Kit editors show line numbers; card heights and scrollbars follow their viewports.
- Details metadata/settings and existing equation/raw-LaTeX blocks remain available; trusted TeX boundaries are not silently treated as prose.
- v2 project and recovery writes reopen correctly; v0/v1 project and v1 recovery reads remain supported, including legacy `.lustrine` paths, without changing SQLite.
- New/opened/recovered document preview retains its trust confirmation; PDF export retains its independent warning.

Passing checks does not approve v0.3.0.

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
- **v0.4.0 — References:** reference management, metadata, citation workflows and bibliography generation.
- **v0.5.0 — Academic Alpha:** figures, tables, cross-references, academic templates, integrated reliability and performance work.

These are planned milestones, not current-release features or commitments. Do not cross the v0.3.0 review gate without explicit authorization, or begin Phase 5 and commercial feature development without separate authorization. See [Architecture](architecture.md), [Rendering](rendering.md) and [Performance](performance.md).
