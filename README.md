# Lustrine

A native, local-first academic writing application in development. **v0.2.0 — Writing Experience** provides one native GPUI Kit code editor with line numbers. Select a section in the nested sidebar to edit only its immediate body as LaTeX; its title, child sections, and siblings are outside that source. The document root shows content before the first section. Add a section, subsection, or subsubsection from the sidebar, name it in the separate one-line field, then press Enter to focus its source. Type LaTeX directly—there are no block cards, block-type dropdown, or slash commands. The app follows system appearance with a native light and dark palette. Portable schema-v2 `.lus` projects, recovery, Details, and whole-document native preview/export remain available.

## Run

From the repository root on Apple Silicon macOS, with stable Rust, Cargo, and Apple's Command Line Tools:

```sh
cargo run --locked
```

Lustrine opens to **Projects**. Create a blank project, open a `.lus` file, import LaTeX, or pick up a recent project. **Recent projects** appears above **Recovery drafts**. Click either heading to collapse that section, or use **Show all** to see more than the default five. **Open sample** opens _Editing in place_, an editable two-page example. Open the project-name menu in the sidebar and choose **Browse projects…** to leave the editor without closing your document, then choose **Resume editing** to return. Save and export are in the same project menu and in **File**.

The left sidebar shows the project name and document search, then **Editor**, **References**, **Assets**, **Document Settings**, and **Packages**, followed by the persistent **Outline**. Each management page replaces Source and Preview until you return to **Editor**. Clicking an outline entry takes you straight to its source; the search icon finds matches in titles and LaTeX source throughout the current document. To insert a reference or reuse an asset, drag its row over **Editor** to reveal Source, then drop at the insertion point.

**Assets** opens in list view, with a grid option. Both show image thumbnails when available and file-type icons otherwise. **Add File…** uses the original filename at the project root; select an existing file to move it.

In **Packages**, use **Enabled** to configure document packages or disable optional additions, and **Manage installed…** to enable local packages. Default packages stay enabled. Use **Browse** to find and install packages from TeX Live. The toggle by the traffic lights collapses the sidebar to icons while keeping project actions, search, and navigation available. Light appearance uses cool near-white surfaces and a soft selection highlight. On macOS, native sidebar blur is used when the window is active and windowed. The sidebar is solid when the window is inactive, fullscreen, or **Reduce transparency** is enabled.

Click the current title to edit it in place, or right-click an outline row to rename it. **Insert citation…** is in the Source toolbar and its right-click menu. To edit the author or custom preamble, click the project name in the sidebar and choose **Document details…**, or find it in **Document settings**. Right-click recent projects, recovery drafts, outline rows, references, assets, and the preview for actions specific to each item. On macOS these menus use AppKit menus with action icons.

Autosave writes separate local recovery drafts, not over the named project. Choose a draft from **Projects** to open it as an unsaved copy. Existing `.lustrine` files remain supported; schema-v2 `.lus` projects remain portable.

Use **Projects → Import LaTeX…** or **File → Import LaTeX Project…** to open a project folder or ZIP. Recognized sections and subsections appear as editable entries in the native outline, including those brought in by ordinary `\input` lines. Edit the preamble and leading source at the document root; **Document Settings → Open source** takes you there because imported layout is managed in LaTeX. Companion files stay unchanged and travel with the project. The first **Save** asks where to create a new `.lus` without changing the original folder or archive. **Export LaTeX…** writes a ZIP for imported projects so it includes companion files. See [Importing a LaTeX project](docs/development.md#importing-a-latex-project) for supported inputs.

Live preview requires rtex 0.0.9 and LuaLaTeX. The Projects screen starts no typesetting. Opening a saved project or the built-in sample, or creating a blank project, starts live preview automatically. LaTeX imports and recovery drafts still ask for confirmation before previewing. **Only open saved projects you trust:** shell escape is disabled, but LuaLaTeX is not sandboxed. The footer under Preview shows progress while it typesets and a page count when ready. **File → Export LaTeX…** writes standard LuaLaTeX source without running TeX. **Export PDF…** requires LuaLaTeX but not rtex, and warns every time, independently of preview trust. Both exports require a new destination filename.

[Development setup](docs/development.md#macos-setup) · [v0.2.0 review walkthrough](docs/development.md#v020-review-walkthrough) · [Historical v0.1.0 walkthrough](docs/development.md#phase-2-review-walkthrough) · [Status](docs/status.md)

[Roadmap](docs/roadmap.md) · [Changelog](CHANGELOG.md) · [Architecture](docs/architecture.md) · [Rendering](docs/rendering.md) · [Historical v0.0.3 benchmarks](docs/performance.md) · [App icon assets](logos/README.md)
