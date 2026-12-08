# Architecture

## v0.1.0 — Document Foundation

Lustrine is one Rust binary. [`src/main.rs`](../src/main.rs) bootstraps GPUI Kit, applies the theme, configures the native window and routes File menu actions to the workspace. The app uses `gpui-kit` 0.11.0 with one compatible GPUI backend. Standard controls use Kit components, including the sidebar and its left-hand toggle, the split group, and the editor's `Textarea`.

### Document and editing

[`src/document.rs`](../src/document.rs) owns the GPUI-independent model: a document has a stable UUID, title, author, settings, an optional custom preamble, and ordered blocks with their own stable UUIDs. The basic editor in [`src/workspace.rs`](../src/workspace.rs) edits one block or metadata field at a time. It can insert and remove paragraphs, headings, display equations, and raw LaTeX blocks and change the Letter/Compact page preset and 10/11/12 pt font size. It does not provide inline rich formatting or cross-block selection. Validated edit transactions and bounded, in-memory undo/redo advance a session-local document revision; history is not stored in the project.

The generator emits deterministic LuaLaTeX independent of IDs, with a managed `article` preamble and required packages (`geometry`, `fontspec`, `unicode-math`, plus `amsmath` when there is a display equation block). It escapes plain text and treats line breaks and tabs in plain fields as spacing. A paragraph break is another block. Equation bodies, raw LaTeX, and the custom preamble are trusted TeX rather than escaped text. Each block maps to a half-open UTF-8 byte range in the generated source. Model validation checks IDs, structure and size, not TeX syntax or safety.

### Project and recovery storage

[`src/storage.rs`](../src/storage.rs) reads the one-file `.lus` JSON project (a versioned envelope containing the document). Existing `.lustrine` files use the same format and remain readable and writable at their original paths. Writes use schema v1; the reader also accepts the legacy flat v0 form and rejects unknown versions. Named saves stage and sync a file beside the destination, publish it atomically, and sync the parent directory on Unix. First save and Save As use no-clobber publication. Ordinary Save checks the existing regular, non-symlink file against the loaded or saved baseline under an advisory lock on the destination directory. The lock coordinates Lustrine writers on Unix, not other apps or sync tools.

The portable project does not depend on the app's local database. SQLite stores recents and has transactional schema migrations; the settings table is reserved, not a separate user-facing settings feature. Recovery snapshots are separate versioned JSON-lines files with session-specific keys; recovery remains usable if SQLite is damaged. [`src/workspace/projects.rs`](../src/workspace/projects.rs) coordinates New/Open/Save/Save As, recents and recovery on a serial storage worker. Dirty edits schedule a debounced snapshot. Named saves attempt recovery before staging the project file. Normal switching and window closure keep a dirty document open if it cannot be preserved. Recovering opens an unsaved copy with a new document ID and the existing block IDs; it never replaces the named original. The original snapshot stays available for explicit discard. Named save and recovery have distinct statuses.

### Preview and export

The preview consumes generated source over the existing rtex 0.0.9 JSON-lines pipeline. The workspace tags events by session and source revision; switching documents stops the old worker, clears its frames, and rejects late events from it. Preview pages are not persisted. [`src/export.rs`](../src/export.rs) writes the generated source as `.tex` or compiles a separate PDF with two bounded LuaLaTeX passes off the UI thread, not from a live preview snapshot. See [Rendering](rendering.md) for the trust guard, dependency split, and export limits.

## Module boundaries

Prefer clear module ownership before splitting into crates. Keep UI state local to its GPUI modules and keep engine process work off the UI thread. The engine adapter must match the pinned upstream protocol rather than an assumed or approximate schema. Keep unsupported or incomplete output visible through diagnostics; do not silently omit content. Do not introduce future storage, networking, or other dependencies before the release that needs them.

See [Roadmap](roadmap.md) for the Phase 2 review gate and [Performance](performance.md) for historical v0.0.3 measurements, not end-to-end screen presentation timings.
