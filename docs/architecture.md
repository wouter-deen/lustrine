# Architecture

## v0.2.0 — Writing Experience

Lustrine is one Rust binary. [`src/main.rs`](../src/main.rs) bootstraps GPUI Kit with a system-adaptive workspace palette, configures the native window and routes project actions to the workspace. The app uses `gpui-kit` 0.11.0 with one compatible GPUI backend. Standard controls use Kit components, including the sidebar and its left-hand toggle, the split group, and one native Kit code editor with line numbers. Kit follows system appearance at launch and when it changes.

### Document and editing

[`src/document.rs`](../src/document.rs) owns the GPUI-independent model: a document has a stable UUID, title, author, settings, an optional custom preamble, and ordered blocks with their own stable UUIDs. Legacy paragraph, heading, list, equation, and raw-LaTeX blocks remain represented in the model. The title is edited at the document root; author and custom preamble are in **Details**. The [**Document settings** panel](../src/workspace/document_settings.rs) edits independent paper size, orientation, margins and numeric body size through the document history. [`src/document/layout.rs`](../src/document/layout.rs) resolves presets and optional overrides, validates page geometry, and emits the same layout for preview and export. Projects without layout overrides retain their original preset output.

The single code editor displays the immediate body of the selected section as LaTeX, with line numbers. It excludes that section's title, children, and siblings; the root view is content before the first section. Existing semantic content is projected to LaTeX for display, not eagerly rewritten in the project. An untouched project therefore retains its original semantic representation when saved. An edited section body is stored in the existing RawLatex blocks, while section titles remain escaped. There are no per-block editor cards, type dropdown, or slash-command surface.

[`src/workspace/sections.rs`](../src/workspace/sections.rs) builds the nested section tree. The icon rail selects the outline or settings panel independently of the editor. In the outline, nested add-section, add-subsection, and add-subsubsection actions create a separate one-line section-name field. Enter moves focus to the new section's source. [`src/workspace/launcher.rs`](../src/workspace/launcher.rs) is the launch screen and in-window project browser. It presents New/Open/Import, recents and recovery from the existing project state. Browsing from the editor leaves the current document mounted in workspace state for **Resume editing**; opening another project uses the existing recovery-preserving switch. Editor and project state remain local to the workspace.

The generator emits deterministic whole-document LuaLaTeX independent of IDs, with the managed preamble and document content. Legacy semantic content is projected into LaTeX, escaping plain text and preserving trusted equation/raw-LaTeX content. Section titles remain escaped; source edits use existing RawLatex blocks. Preview and export operate on the whole document, not only the selected section. Model validation checks IDs, structure and size, not TeX syntax or safety.

### Project and recovery storage

[`src/storage.rs`](../src/storage.rs) reads the one-file `.lus` JSON project (a versioned envelope containing the document) and writes schema v2. It reads legacy flat v0 and envelope v1 projects as well as v2, and rejects unknown versions. Existing `.lustrine` files use the same format and remain readable and writable at their original paths. Recovery writes v2 snapshots and reads v1 snapshots. The local SQLite database and its schema are unchanged for this release. Named saves stage and sync a file beside the destination, publish it atomically, and sync the parent directory on Unix. First save and Save As use no-clobber publication. Ordinary Save checks the existing regular, non-symlink file against the loaded or saved baseline under an advisory lock on the destination directory. The lock coordinates Lustrine writers on Unix, not other apps or sync tools.

The portable project does not depend on the app's local database. SQLite stores recents and has transactional schema migrations; the settings table is reserved, not a separate user-facing settings feature. Recovery snapshots are separate versioned JSON-lines files with session-specific keys; recovery remains usable if SQLite is damaged. [`src/workspace/projects.rs`](../src/workspace/projects.rs) coordinates New/Open/Save/Save As, recents and recovery on a serial storage worker. Dirty edits schedule a debounced snapshot. Named saves attempt recovery before staging the project file. Normal switching and window closure keep a dirty document open if it cannot be preserved. Recovering opens an unsaved copy with a new document ID and the existing block IDs; it never replaces the named original. The original snapshot stays available for explicit discard. Named save and recovery have distinct statuses.

### Preview and export

The preview consumes generated source over the existing rtex 0.0.9 JSON-lines pipeline. The workspace tags events by session and source revision; switching documents stops the old worker, clears its frames, and rejects late events from it. Preview pages are not persisted. [`src/export.rs`](../src/export.rs) writes the generated source as `.tex` or compiles a separate PDF with two bounded LuaLaTeX passes off the UI thread, not from a live preview snapshot. See [Rendering](rendering.md) for the trust guard, dependency split, and export limits.

## Repository layout

| Path                                                                                             | What belongs here                                                                                                                               |
| ------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/main.rs`, `src/dock_icon.rs`                                                                | App startup, native menu and window wiring, and Dock icon integration.                                                                          |
| `src/workspace.rs`, `src/workspace/`                                                             | GPUI Kit workspace and editor, preview controls, project commands and their UI tests.                                                           |
| `src/document.rs`, `src/storage.rs`, `src/storage/`                                              | GPUI-independent document model, portable project format, recents and recovery persistence.                                                     |
| `src/engine.rs`, `src/engine/`, `src/preview.rs`, `src/render.rs`, `src/pdf.rs`, `src/export.rs` | rtex process and protocol, preview frame preparation, native drawing, PDF fallback rasterization and standalone export, respectively.           |
| `fixtures/`                                                                                      | Versioned TeX inputs and the small benchmark and reference-render helpers that use them. Generated comparison output is ignored.                |
| `logos/`                                                                                         | Original artwork, generated platform icons and their regeneration script. The macOS icon is embedded at build time.                             |
| `docs/`                                                                                          | Architecture, development and review instructions, release gates, and historical verification.                                                  |
| `target/`, `.lustrine-tools/`                                                                    | Ignored Cargo output and local preview tooling/cache, respectively. Keep the local engine outside `target/` so `cargo clean` doesn't remove it. |

## Module boundaries

Keep a single binary and prefer private child modules (`module.rs` with `module/`) when a responsibility becomes hard to navigate. Keep tests beside the code they exercise, in a `tests` submodule when useful. The workspace coordinates the section tree, selected-section editor, preview, and project workflows. Keep UI state in its GPUI modules. Don't rename or move directories just for symmetry, or introduce a crate without a concrete build or reuse need.

Keep UI state local to its GPUI modules and keep engine process work off the UI thread. The engine adapter must match the pinned upstream protocol rather than an assumed or approximate schema. Keep unsupported or incomplete output visible through diagnostics; do not silently omit content. Do not introduce future storage, networking, or other dependencies before the release that needs them.

See [Roadmap](roadmap.md) for the v0.2.0 review gate and deferred v0.3.0 scope, and [Performance](performance.md) for historical v0.0.3 measurements, not end-to-end screen presentation timings.
