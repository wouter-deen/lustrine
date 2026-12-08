# Roadmap

Only **v0.0.1 — Foundation** is approved for implementation. Each later version is planned, not authorization to begin work. Stop at each release boundary for operator review and wait for explicit approval before starting the next release.

## v0.0.1 — Foundation (current release)

Establish a native application bootstrap, semantic dark theme, title bar and workspace layout. The workspace includes a resizable editor/preview arrangement, explicit unavailable states for typesetting and formatting, and an in-memory plain-text scratch document. No file operations or rendering are in scope. Review visual identity, layout, density and native feel.

## Planned releases

- **v0.0.2 — First typesetting:** rtex/LuaLaTeX integration, asynchronous engine adapter, display-list decoding and direct GPUI rendering, with correctness fixtures and diagnostics. Do not substitute rasterized PDF as the primary renderer.
- **v0.0.3 — Real-time preview:** incremental updates, revision handling, caches, multipage preview, zoom, recovery and initial performance benchmarks.
- **v0.1.0 — Document foundation:** structured document model, deterministic LaTeX generation, project persistence, database, save/open workflows and basic export.
- **v0.2.0 — Writing experience:** structured editing, selection, clipboard, formatting, outline, commands and undo/redo.
- **v0.3.0 — Mathematics and styling:** equation workflows, templates, settings, light theme, view modes and diagnostics.
- **v0.4.0 — References:** reference management, metadata, citation workflows and bibliography generation.
- **v0.5.0 — Academic Alpha:** figures, tables, cross-references, academic templates, integrated reliability and performance work.

These are planned milestones, not current-release features or commitments. Do not begin Phase 5 or commercial feature development without separate authorization. See [Architecture](architecture.md), [Rendering](rendering.md) and [Performance](performance.md).
