# Lustrine

A native, local-first academic writing application in development. **v0.2.0 — Writing Experience** presents every semantic block in its own native GPUI Kit Editor, stacked in document order with a type label and the standard code-editor line numbers. The sidebar is a section tree rooted at the document. The workspace uses the default Kit appearance. A shared semantic projection supports block-boundary navigation, keyboard selection (including Shift+arrows and select-all), plain-text paste/copy, and common undo. Long blocks are limited to 20 display rows and scroll internally. Mouse dragging selects within a card; use the keyboard to select across cards. Portable `.lus` projects, recovery drafts, metadata, display equations, raw LaTeX, and native multipage preview remain part of the application. Rich-text clipboard interchange with other apps is not promised.

## Run

From the repository root on Apple Silicon macOS, with stable Rust, Cargo, and Apple's Command Line Tools:

```sh
cargo run --locked
```

The app opens **Editing in place**, an unsaved, editable two-page sample. Select the document in the sidebar and click **Add section**. Select a section or subsection to add a child at the next level. Click a tree entry to jump to its editor. Use the type dropdown to change the current block, the **Block** menu to insert, move, or remove blocks, and `/` in an empty paragraph to open block commands. **Details** retains the document metadata and settings. Use **File → Save** to create a named `.lus` file and **Open Project…** or **Recent projects** to reopen one. Existing `.lustrine` files still open and save at their original paths; use **Save As…** to make a `.lus` copy. Autosave writes separate local **Recovery drafts**; it does not update a named project file. A recovered draft opens as an unsaved copy. Native project save/recovery and live preview remain unchanged.

**Start live** requires rtex 0.0.9 and LuaLaTeX. The built-in sample starts on request without a separate trust dialog; new, opened, and recovered documents require confirmation before their first preview. **File → Export LaTeX…** writes standard LuaLaTeX source without running TeX. **Export PDF…** requires LuaLaTeX but not rtex, and warns every time, independently of preview trust. Only preview or compile source you trust: shell escape is disabled, but LuaLaTeX is not sandboxed. Both exports require a new destination filename.

[Development setup](docs/development.md#macos-setup) · [v0.2.0 review walkthrough](docs/development.md#v020-review-walkthrough) · [Historical Phase 2 walkthrough](docs/development.md#phase-2-review-walkthrough) · [Status](docs/status.md)

[Roadmap](docs/roadmap.md) · [Changelog](CHANGELOG.md) · [Architecture](docs/architecture.md) · [Rendering](docs/rendering.md) · [Historical v0.0.3 benchmarks](docs/performance.md) · [App icon assets](logos/README.md)
