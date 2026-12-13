# Lustrine

A native, local-first academic writing application in development. **v0.2.0 — Writing Experience** provides one native GPUI Kit code editor with line numbers. Select a section in the nested sidebar to edit only its immediate body as LaTeX; its title, child sections, and siblings are outside that source. The document root shows content before the first section. Add a section, subsection, or subsubsection from the sidebar, name it in the separate one-line field, then press Enter to focus its source. Type LaTeX directly—there are no block cards, block-type dropdown, or slash commands. The app follows system appearance with a native light and dark palette. Portable schema-v2 `.lus` projects, recovery, Details, and whole-document native preview/export remain available.

## Run

From the repository root on Apple Silicon macOS, with stable Rust, Cargo, and Apple's Command Line Tools:

```sh
cargo run --locked
```

Lustrine opens to **Projects**. Create a blank project, open a `.lus` file, import LaTeX, or pick up a recent project. **Open sample** opens _Editing in place_, an editable two-page example. Open the project-name menu in the sidebar and choose **Browse projects…** to leave the editor without closing your document, then choose **Resume editing** to return. Save and export are in the same project menu and in **File**.

The editor and preview sit beside a single left sidebar, without a separate app toolbar. Use the sidebar tabs to switch among Outline, References, Assets, Document Settings, and Packages. In **Packages**, use **Enabled** to configure or disable document packages and **Manage installed…** to enable local packages. Use **Browse** to find and install packages from TeX Live. Click the active tab or use the toggle by the traffic lights to collapse it. The collapsed sidebar keeps project actions and navigation available. The workspace follows a zinc palette; the macOS sidebar is translucent white in light mode, with the same material showing around both rounded left corners of the workspace. **Reduce transparency** makes the sidebar solid.

Click the current title to edit it in place, or right-click an outline row to rename it. **Insert citation…** is in the Source toolbar and its right-click menu. To edit the author or custom preamble, click the project name in the sidebar and choose **Document details…**, or find it in **Document settings**. Right-click recent projects, recovery drafts, outline rows, references, assets, and the preview for actions specific to each item. On macOS these menus use AppKit menus with action icons.

Autosave writes separate local recovery drafts, not over the named project. Choose a draft from **Projects** to open it as an unsaved copy. Existing `.lustrine` files remain supported; schema-v2 `.lus` projects remain portable.

Use **Projects → Import LaTeX…** or **File → Import LaTeX Project…** to open a project folder or ZIP. Recognized sections and subsections appear as editable entries in the native outline, including those brought in by ordinary `\input` lines. Edit the preamble and leading source at the document root. Companion files stay unchanged and travel with the project. The first **Save** asks where to create a new `.lus` without changing the original folder or archive. **Export LaTeX…** writes a ZIP for imported projects so it includes companion files. See [Importing a LaTeX project](docs/development.md#importing-a-latex-project) for supported inputs.

Live preview requires rtex 0.0.9 and LuaLaTeX. The Projects screen starts no typesetting. Opening the built-in sample or creating a blank project starts live preview automatically. Opening or importing an existing project immediately asks whether you trust it; confirming starts live preview. The footer under Preview shows progress while it typesets and a page count when ready. **File → Export LaTeX…** writes standard LuaLaTeX source without running TeX. **Export PDF…** requires LuaLaTeX but not rtex, and warns every time, independently of preview trust. Only preview or compile source you trust: shell escape is disabled, but LuaLaTeX is not sandboxed. Both exports require a new destination filename.

[Development setup](docs/development.md#macos-setup) · [v0.2.0 review walkthrough](docs/development.md#v020-review-walkthrough) · [Historical v0.1.0 walkthrough](docs/development.md#phase-2-review-walkthrough) · [Status](docs/status.md)

[Roadmap](docs/roadmap.md) · [Changelog](CHANGELOG.md) · [Architecture](docs/architecture.md) · [Rendering](docs/rendering.md) · [Historical v0.0.3 benchmarks](docs/performance.md) · [App icon assets](logos/README.md)
