# Roadmap

The operator approved **v0.0.3 — Real-time Preview** and authorized **Phase 2** for **v0.1.0 — Document Foundation**. Stop at the v0.1.0 review boundary. Do not start **v0.2.0 — Writing Experience** without explicit operator approval.

## v0.1.0 — Document Foundation (current release)

[Master prompt §11](../master-prompt.md#11-phase-2--document-engine-and-persistence) defines the Phase 2 scope and exit criteria. This release adds the structured document model, basic block editing and undo/redo, deterministic LaTeX generation, portable project files, SQLite recents, recovery drafts, and basic LaTeX/PDF export. Rich-text editing is not in this release.

Review creation, save/close/reopen, portability, recovery and failed-save behavior, undo/redo, native preview updates and document switching, and exported source and PDF. Use the [Phase 2 review walkthrough](development.md#phase-2-review-walkthrough) and [development checks](development.md#checks); the operator records actual verification in [Status](status.md). Passing checks does not approve the next release.

## v0.0.3 — Real-time Preview (approved)

Phase 1 added persistent LuaLaTeX sessions, revision-aware paragraph replacement, page deltas, scroll and zoom, supported color and images, and optional PDF fallback for the in-memory scratch fixture. See the [v0.0.3 changelog](../CHANGELOG.md#003--live-multipage-preview) and [historical benchmarks](performance.md).

## v0.0.2 — First Typesetting

Verify genuine rtex/LuaLaTeX output, decoded into exact OpenType/TrueType glyph outlines and rules drawn directly by GPUI. Include an editable LaTeX fixture, diagnostics and a reference PDF comparison. The preview is explicit, first-page-only, and limited to trusted source. Keep the sidebar toggle on the left with the sidebar.

## Prior release

**v0.0.1 — Foundation:** native window, semantic dark theme, resizable workspace and temporary scratch input.

## Planned releases

- **v0.2.0 — Writing Experience:** rich-text editing, cross-block selection and clipboard interactions, inline formatting, lists, outline, commands, block reordering, and editor-level undo/redo.
- **v0.3.0 — Mathematics and styling:** equation workflows, templates, settings, light theme, view modes and diagnostics.
- **v0.4.0 — References:** reference management, metadata, citation workflows and bibliography generation.
- **v0.5.0 — Academic Alpha:** figures, tables, cross-references, academic templates, integrated reliability and performance work.

These are planned milestones, not current-release features or commitments. Do not begin Phase 5 or commercial feature development without separate authorization. See [Architecture](architecture.md), [Rendering](rendering.md) and [Performance](performance.md).
