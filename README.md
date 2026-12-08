# Lustrine

A native, local-first academic writing application in development. **v0.1.0 — Document Foundation** adds a basic block editor, portable `.lus` projects, recovery drafts, and LaTeX and PDF export alongside the native multipage preview. This is not a rich-text editor.

## Run

From the repository root on Apple Silicon macOS, with stable Rust, Cargo, and Apple's Command Line Tools:

```sh
cargo run --locked
```

The app opens **Editing in place**, an unsaved, editable two-page sample. Use the block controls to work on a paragraph, heading, display equation, or raw LaTeX block one at a time. Use **File → Save** to create a named `.lus` file and **Open Project…** or **Recent projects** to reopen one. Existing `.lustrine` files still open and save in place; use **Save As…** to make a `.lus` copy. Autosave writes separate local **Recovery drafts**; it does not update a named project file. A recovered draft opens as an unsaved copy.

**Start live** requires rtex 0.0.9 and LuaLaTeX. The built-in sample starts on request without a separate trust dialog; new, opened, and recovered documents require confirmation before their first preview. **File → Export LaTeX…** writes standard LuaLaTeX source without running TeX. **Export PDF…** requires LuaLaTeX but not rtex, and warns every time. Only preview or compile source you trust: shell escape is disabled, but LuaLaTeX is not sandboxed. Both exports require a new destination filename.

[Development setup](docs/development.md#macos-setup) · [Phase 2 review walkthrough](docs/development.md#phase-2-review-walkthrough) · [Verification record](docs/status.md)

[Roadmap](docs/roadmap.md) · [Changelog](CHANGELOG.md) · [Architecture](docs/architecture.md) · [Rendering](docs/rendering.md) · [Historical v0.0.3 benchmarks](docs/performance.md) · [App icon assets](logos/README.md)
