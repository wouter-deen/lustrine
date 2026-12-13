# Development

## macOS setup

The application targets Apple Silicon macOS. Install stable Rust (including `rustfmt` and `clippy`) and Apple's Command Line Tools if needed:

```sh
xcode-select --install
rustup toolchain install stable --component rustfmt --component clippy
```

Launch with `cargo run --locked` from the repository root. The executable is named `Lustrine` (capital L), so macOS uses the same name when running it without an app bundle. Editing, saving/opening `.lus` projects, and writing `.tex` exports do not need a TeX installation. SQLite is bundled through `rusqlite`; no separate SQLite install is needed.

For live preview, build the pinned rtex release from the repository root. Keep it outside Cargo's `target/` directory so `cargo clean` cannot remove the engine:

```sh
git clone --depth 1 --branch v0.0.9 https://github.com/HenryXiaoYang/realtime-tex.git .lustrine-tools/realtime-tex
cargo build --manifest-path .lustrine-tools/realtime-tex/Cargo.toml --release --locked -p rtex-cli
```

Lustrine finds this checkout's engine even if a launcher uses a custom build directory or doesn't inherit your shell environment. It also recognizes the older `target/realtime-tex` development layout and a staged `rtex/bin/rtex` plus `rtex/share/rtex/tex` inside `.lustrine-tools`. Install MacTeX/TeX Live with `lualatex`, `geometry`, `fontspec`, `unicode-math`, `amsmath`, `babel` with `babel-english`, `csquotes`, `biblatex`, `graphicx`, `hyperref`, and Latin Modern Roman and Math. The same TeX installation supports standalone PDF export, which does not require rtex. For preview setup and launch, run:

```sh
.lustrine-tools/realtime-tex/target/release/rtex doctor
cargo run --locked
```

If you run outside the build checkout and its local engine isn't available, put rtex on `PATH` or set `LUSTRINE_RTEX` to its absolute path. Resolution order is `LUSTRINE_RTEX`, checkout-local engine, then `PATH`. For preview and PDF export, set `RTEX_TEXLIVE_BIN` to the TeX Live binary directory containing `lualatex`. When unset, Lustrine uses `PATH` and falls back to MacTeX's `/Library/TeX/texbin` on macOS. PDF export rejects an empty or invalid explicit override rather than falling back. `RTEX_TEXDIR` locates **rtex's** `tex/` support files only. Ghostscript is optional for preview fallback and required by the fallback/rasterization tests; `LUSTRINE_GS` can select an absolute executable path. It is not required for PDF export.

### LaTeX autocomplete

The source editor merges built-in suggestions with literal command and environment declarations from the custom preamble, other sections, and installed TeX sources. It discovers installed sources once per launch in the background using `kpsewhich` from `RTEX_TEXLIVE_BIN`, `PATH`, or the MacTeX fallback. Restart the app after installing packages. Suggestions show package names such as `booktabs` where the index can identify them, not source filenames. Literal inputs can link helper files to a package; unknown or ambiguous helper owners are left unlabeled. A label does not mean the package is loaded, and accepting a suggestion does not load it. Without TeX, built-in and per-project suggestions still work.

Accepting a command with known required groups inserts empty braces and puts the caret in the first group: for example, `\frac{}{}`, `\sqrt{}`, and `\textbf{}`. Completion leaves existing arguments, option brackets, and stars in place. It does not guess argument groups for arbitrary macros or a matching delimiter for commands such as `\left`.

Accept `\begin` or `\end` to insert braces and open the environment suggestions. For a new `\begin{…}`, selecting an environment inserts the matching `\end{…}` and puts the caret on the indented body line. When editing an existing opener, accepting another name updates its literal closing tag in the same section without rewriting the body. Detection is based on source nesting, not TeX expansion. `\end{…}` suggestions complete only the closing command.

This is a static index, not a TeX run: it can find common declaration forms such as `\newcommand`, `\NewDocumentCommand`, and `\newenvironment`, but does not expand computed names, evaluate conditionals, infer exact TeX scope, or follow project `\input` paths. Preview/export trust prompts are unchanged.

### Document settings

**Document settings → Page layout** offers starting presets and independent paper size (Letter, A4, Compact), orientation, and four margins in centimeters. A change marks the layout **Customized**; **Reset to preset** restores the last selected preset. Switching paper size or orientation keeps the margins if they still leave at least 1 cm of text area on each axis. **Link margins** applies the next margin edit to all four sides. Under **Advanced…**, clear **Note width** to use the class default.

**Typography → Body size** accepts 6–36 TeX points, with up to two decimal places. Standard 10/11/12 pt still use the corresponding `article` class options; other values set the normal text size without rescaling the class's headings or other size commands. Press Return or leave a numeric field to apply it. Invalid values do not change the document. Committed settings are undoable and shared by preview, LaTeX export, and PDF export.

The same `.lus` schema v2 continues to read older layouts and sizes unchanged. A customized layout adds an optional `layout` field, and a nonstandard size uses an extended `font_size` value. Older builds reject settings they don't understand, including the new A4 preset, rather than silently discarding them.

### Package Store and document packages

The third sidebar tab, **Package Store**, searches by package name or description. The first non-empty search loads the catalog; further typing filters it locally. Press Return in the search field to refresh or retry. Lustrine runs `tlmgr` alongside the LuaLaTeX used for PDF export and preview and requires repository verification. If the configured mirror is for a newer release, Lustrine tries the verified historic archive for the installed release and labels it as frozen. Installations use the catalog’s source and do not change the saved mirror, switch TeX installations, elevate privileges, or enable packages in the current document. Use a writable TeX installation for in-app installs. CTAN links open in your browser.

**Settings → Enabled packages** shows the document’s managed packages, including entries that are missing or suspended, plus the built-in `geometry` package that applies the page preset. Uncheck a managed package’s card to remove it from this list. Choose **Manage installed…** to scroll or search the local inventory and check or uncheck packages; entries supplied by Lustrine or a custom preamble are identified there. Discovery uses `.sty` files from the selected LuaLaTeX installation’s absolute TeX search trees, including local trees, but labels omit `.sty`. TeX Live distribution IDs may differ from these names. Use **Refresh** in the dialog after installing packages outside the app. The separate autocomplete index still requires an app restart to pick up newly installed commands.

From **Enabled packages**, choose **Configure…** to open visual options for Babel, BibLaTeX, xcolor, Microtype, or Hyperref. Changes apply immediately; choose **Done** to close the dialog. Other packages use their defaults and have a documentation search link. Visual controls cover a curated subset, not all options or package versions. **Reset** (or **Reset to package default**) omits that option from generated LaTeX.

New blank projects use **A4** with 2 cm top and bottom margins, 3 cm left and right margins, and a 1.75 cm margin-note width. They enable `amsmath`, `babel` with English, `csquotes`, `biblatex` with `sorting=none` (citation order), `graphicx`, and `hyperref` with `colorlinks=true,allcolors=blue`. These defaults do not change existing projects; **Letter** and **Letter (1 in)** remain available. Lustrine still loads `amsmath` before `unicode-math` when a document contains equations or raw LaTeX, even if the managed entry is disabled. Trusted builds can run Biber for bundled bibliographies; enabling the package alone does not attach a bibliography.

Managed choices are undoable and travel in the same `.lus` file. No package files are embedded. The optional schema-v2 `packages` field is omitted for package-free documents; older builds that don’t understand the field reject documents that contain it rather than silently discarding their settings. Literal `\usepackage` and `\RequirePackage` declarations in the custom preamble take precedence over managed entries; compound or computed TeX dependencies cannot be inferred. Lustrine keeps its built-in packages and does not rewrite the custom preamble. Preview and PDF export still require trusted source; enabled packages can execute TeX/Lua code.

### LuaTeX font cache

The first run for a TeX installation can take several seconds while LuaTeX indexes fonts. For live preview, Lustrine reuses only `TEXMFCACHE` under `.lustrine-tools/cache/`, separately for each resolved TeX installation; the compilation working directory, `TMPDIR`, and `TEXMFVAR` remain temporary and private to each session. Set `LUSTRINE_TEX_CACHE=off` to diagnose a preview cache issue or measure a genuinely cold run. PDF export uses its own temporary cache. Lustrine does not modify MacTeX's configuration.

### Local state for review

On macOS, project history (recents and recovery) lives under `~/Library/Application Support/Lustrine/` in `state.sqlite3` and `recovery/`, respectively. Open **Project history** from the title bar when entries exist. Set `LUSTRINE_DATA_DIR` to a separate writable directory for a clean review without changing your usual recents or drafts. Reuse that directory across launches when checking recovery. New `.lus` files go wherever you choose in the save picker. Open an existing `.lustrine` file as before; **Save** preserves its path, and **Save As…** writes a `.lus` copy.

## Checks

From the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
cargo run --locked
```

The standard test suite covers document, storage, and preview behavior without requiring external TeX tools. With rtex, TeX Live, and Ghostscript configured, run the real-engine opt-in suite:

```sh
cargo test --locked -- --ignored --skip real_amas_import --skip real_rtex_typing_pipeline --skip real_rtex_blank_startup --skip installed_tex_catalog --skip real_package_repository_catalog --skip real_crossref_lookup --skip real_datacite_lookup --skip real_public_reference_link --test-threads=2
```

This suite covers real rtex rendering and updates, fallback, and the workspace sample. It also checks the preview-independent whole-document `.tex` and PDF export workflow and runs `real_lualatex_export` to check two-pass reference resolution and preservation of an existing PDF when compilation fails. To run just that test on Unix with TeX Live (no rtex or Ghostscript required):

```sh
cargo test --locked real_lualatex_export -- --ignored
```

With TeX Live, expl3, xcolor, booktabs, unicode-math, TikZ, and siunitx installed, verify the on-disk completion index independently of compilation:

```sh
cargo test --locked installed_tex_catalog -- --ignored
```

To check the Package Store without installing anything, run `cargo test --locked real_package_repository_catalog -- --ignored --nocapture`. This contacts the network and prints which archive release was used, if any. For link lookup, run `cargo test --locked real_crossref_lookup -- --ignored --nocapture`, `cargo test --locked real_datacite_lookup -- --ignored --nocapture`, and `cargo test --locked real_public_reference_link -- --ignored --nocapture` separately. They contact public registries or a public web page.

Use the [v0.2.0 review walkthrough](#v020-review-walkthrough) to inspect the current writing experience and preview. Run the [startup](performance.md#blank-project-startup) and [typing](performance.md#lustrine-live-preview-pipeline-v003-follow-up) timing benchmarks separately, without competing tests. Record actual check results and platform limitations in [Status](status.md); this document makes no claim that the checks or walkthrough were run. Passing checks alone does not authorize v0.3.0.

## v0.2.0 review walkthrough

This is a test plan, not a verification report. Use disposable files and a separate `LUSTRINE_DATA_DIR` if you want to avoid affecting existing local state. Use only source you trust for preview or PDF export: LuaLaTeX is not sandboxed.

1. **Check system appearance and the editor.** Launch the unsaved **Editing in place** sample. Confirm the workspace follows the current system appearance and uses Kit's default theme with a gray selection highlight. The single native code editor should have line numbers. Select the root and confirm its source is the leading content before the first section; select a section and confirm its source excludes the section title, children, and siblings. Type LaTeX directly. Try `\fr` and press Tab to complete `\frac{}{}` with the caret in the numerator. Type `\tex`, navigate with Up/Down, then press Enter to accept a suggestion; Undo should restore the prefix. Type `\beg` and press Enter to insert `\begin{}` and open environment suggestions. Select `equation` and confirm there is exactly one closing brace on `\begin{equation}`, a matching `\end{equation}`, and an indented body line with the caret. Replace the opening name with `des` and accept `description`: both tags should change without adding another closing tag or touching the body. Undo should restore both tags to their pre-completion state in one step. Backspace refreshes an open menu for the shorter prefix; deleting the backslash or pressing Escape closes it. Plain text and `%` comments should not open it. Put `\newcommand{\myDemo}{demo}` in **Details → Custom preamble**, return to the source, and type `\myDem`. With TeX Live and `booktabs` installed, try `\topru` after startup indexing completes. With a command prefix near a soft-wrap boundary, toggle the menu and confirm the text stays in place.
2. **Create, navigate, and remove nested sections.** Start a blank project. Use **Add section** at the bottom of the outline sidebar, then type a name into the separate one-line field and press Enter. Confirm focus moves to the new section's source. Right-click its tree row to add a subsection, then right-click the subsection to add a subsubsection. Verify the tree nesting and that selecting each entry changes the source shown. With the subsubsection open, right-click the subsection and choose **Remove section…**. Cancel once, then confirm. Its source and descendants should be removed, the surviving parent should open, and Undo and Redo should restore and remove that branch in one step each. Right-click empty space in the outline while a section is selected and choose **Add section**. It should create a top-level section, not a child of the selection. The document root's menu also only offers **Add section**. Confirm the outline sidebar has no New/Open buttons; those actions are in the **File** menu. There are no block cards, type dropdown, or slash commands.
3. **Check projection and preservation.** Open a disposable project containing legacy semantic blocks. Confirm their content appears as LaTeX in the editor. Save without editing and verify the project retains its previous semantic content. Then edit a selected section's source and save; verify the edited body is represented by existing RawLatex blocks, the section title remains escaped, and other sections and untouched content remain intact.
4. **Check project history and document settings.** Switch between **Document outline** and **Document settings** using the icon rail and confirm the same section remains open in the editor. Choose a page preset, switch to A4 landscape, edit one margin, and enter `13.5` in **Body size**. Check **Customized**, that the paper-size change preserves the margins, and that Undo and Redo restore the values. Enable **Link margins** and edit a margin to change all four in one step. Try an out-of-range value and check that the preview stays unchanged. **Reset to preset** restores the page layout without changing the body size. Open **Details** to inspect the author and custom preamble. Use the title-bar **Project history** when recents or recovery entries exist. Save a `.lus` project, close and reopen it, and compare section structure, source, metadata, and settings. With disposable copies, open v0/v1 projects and a v1 recovery snapshot, then confirm subsequent writes use schema v2. Confirm existing `.lustrine` files still open and save at their original paths; Save As can create a `.lus` copy.
5. **Check whole-document preview/export and trust prompts.** With rtex 0.0.9 and LuaLaTeX configured, launch the app and confirm that the built-in sample renders two pages without a click or prompt. Then open a known-safe project from the picker, recents, or recovery. It should ask for trust immediately and start live preview if you confirm. Cancel once and check that preview stays stopped and **Start live** lets you retry. Confirm preview follows edits and reflects the whole document, not only the selected section. Choose **New Project** and confirm that the blank page renders without a prompt or a click on **Start live**. Export LaTeX and PDF from trusted content and confirm each covers the whole document. PDF export asks independently every time. Shell escape is disabled, but LuaLaTeX is not sandboxed; do not preview or compile untrusted source.

### Importing a LaTeX project

1. Choose **File → Import LaTeX Project…** and select a folder or ZIP. A single wrapping directory in a ZIP is unwrapped. Lustrine looks for a UTF-8 `.tex` file with a literal `\documentclass` or `\begin{document}`. It prefers the shallowest location, then `main.tex`, then a file that starts the document body over one that only declares the class. If the choice is still ambiguous, rename the entry file to `main.tex` or put the intended project in its own folder.
2. Open the **Document outline** to edit literal `\section`, `\subsection`, and `\subsubsection` bodies. Lustrine follows standalone `\input{relative/path}` lines in the document body when the imported fragment contains sections. It preserves heading numbering, optional short titles, and LaTeX markup on unchanged titles. The root shows the entry's preamble and leading source; the trailing bibliography command and document end stay outside movable sections. `\include`, macro-generated headings, and other companion files remain LaTeX source or bundled files. If there are no recognized sections, edit the original entry source directly. Edit layout and packages in LaTeX rather than in Document Settings.

    The build uses the selected project root for relative paths; absolute and external dependencies are not copied. ZIPs can use stored or deflate compression. Links and unsafe paths are rejected; `.git`, `.DS_Store`, and `__MACOSX` are skipped. Imports are bounded to 4,096 entries, 2 MiB of editable/generated source, 24 MiB of companion files, and a 64 MiB input ZIP. Live preview accepts up to 256 KiB of generated entry source.

3. Cancel the preview trust prompt to verify that import and Save require no TeX execution. Choose **Save**, cancel the Save dialog once, then save a new `.lus`. Edit a nested section and Save again; only the `.lus` should change. Move the original folder or ZIP away and reopen the saved copy. On trusted input, confirm preview and PDF export resolve relative files. EPS graphics referenced with their extension can be converted in the temporary build using Ghostscript, without enabling shell escape. PDF export runs Biber from the selected TeX Live installation when an imported project uses a local bundled BibTeX bibliography with BibLaTeX. **Export LaTeX…** writes a ZIP with the edited entry source and the original companions.

    Imported previews can draw standard TeX Live Type 1 fonts from unreencoded `pdftex.map` entries and preserve LaTeX link colors. EPS images are converted in the private workspace; the native page uses an image for the graphic only, not for the whole page. Unknown font mappings and unsupported drawing operations still take the normal PDF fallback path. Successful intermediate passes can show provisional pages but do not report temporary citation and rerun warnings as final diagnostics.

    The private AMAS sample is not checked in. To repeat the end-to-end import, `.lus` reopen, all-native 27-page preview, and PDF export test, set `LUSTRINE_AMAS_ZIP` to the absolute path of the trusted archive and run `cargo test --locked real_amas_import -- --ignored --nocapture`. Use `RTEX_TEXLIVE_BIN` to select the TeX Live installation to test.

### Package Store walkthrough

Use a disposable project and a writable test TeX Live installation with a matching verified repository for the install step. Select **Package Store** and type `xcolor` or another package in the search field. Check that results appear without clicking a Browse button, and that an archive is labeled if a newer configured mirror was incompatible. Cancel an installation once, then confirm and verify that the search result is marked installed and that no document settings change. In **Settings → Enabled packages**, confirm `geometry` is already checked and cannot be disabled, and `xcolor` is absent until enabled. Choose **Manage installed…**, scroll the list without changing pages, then search for `xcolor`, check it, and choose **Done**. Confirm that the card now appears as `xcolor`, without the `.sty` suffix. Choose **Configure…**, set **dvips color names** to **On**, and close the dialog. Add `\textcolor{RoyalBlue}{Package configured}` as source, start live preview with trusted content, and export a PDF. Undo/redo the option; re-save and reopen the project and confirm it persists. Add a literal `\usepackage[dvipsnames]{xcolor}` in **Details → Custom preamble** and check that Settings suspends the managed entry and the generated source loads it only once. On a TeX installation without an enabled `.sty`, check that the document warning links back to package settings without installing anything.

### References walkthrough

1. Copy an article link, news link, or DOI. Open **References** (book icon) and press **Cmd+V** in the focused top field, or click **Paste**. Lustrine looks it up, saves it in the device-local **Library**, and brings the result to the top. Pasting an already-saved DOI or URL shows the existing entry rather than duplicating it. **Document** shows the current project’s copies. Use **Manual…** if metadata is unavailable or click the saved row to correct its BibTeX. Search by key/title/author/publication/year/DOI/URL and filter by entry type offline.
2. **Import…** merges UTF-8 `.bib` source into the active collection; **More → Export BibTeX…** makes a standalone `.bib` without overwriting an existing file. Imports preserve comments and directives and reject duplicate keys (case-insensitive) or normalized DOIs in the destination or incoming file. Deleting and editing an individual entry leaves its neighbors untouched. A library entry’s **Add to document** copies that entry, so future library edits do not affect the document. For entries that depend on other entries or `@string` macros, import the complete `.bib` so those dependencies accompany them.
3. Drag a reference from the Library or Document list and release it at a spot in the LaTeX source editor. The citation appears at that spot, not at the previous caret; a new Library reference is attached in the same undoable action. Confirm Undo/Redo, then save and reopen the `.lus` without the source `.bib` or a connection. Alternatively choose **Cite…** in the writing toolbar to search and insert an already-attached reference at the caret or over the active selection. Global data lives in `references.sqlite3` beside local state (also respects `LUSTRINE_DATA_DIR`); document references and bibliography style travel in `.lus`. Adding a literal library reference refreshes a running preview automatically, including when it creates the first bibliography file. A paused or untrusted preview stays paused. Importing a raw `.bib` into the document, or attaching a library entry that uses TeX commands or BibTeX macros, pauses preview until trusted again.
4. In a native project, select Numeric, Author–year, or Alphabetic in **Style** and confirm the cited bibliography in trusted preview and PDF export. Lustrine stages `references.bib`, configures BibLaTeX, and prints cited entries. LaTeX export is a ZIP when companions exist. An explicit BibLaTeX load in the custom preamble takes precedence over the sidebar style. For an imported LaTeX project, switch between the existing bundled `.bib` files and edit their entries; LaTeX source remains in charge of resource paths, style, backend, and bibliography placement. Biber/PDF requires supported local bundled resources.

**How link lookup works.** An exact DOI uses [Crossref](https://www.crossref.org/documentation/retrieve-metadata/rest-api/) first, then [DataCite](https://support.datacite.org/docs/api-get-doi) if Crossref has no record. Publisher pages can also declare a DOI or citation fields in [Highwire/Dublin Core tags](https://scholar.google.com/intl/en/scholar/inclusion.html). For news and general web pages, Lustrine reads [Schema.org article metadata](https://schema.org/NewsArticle), Open Graph, or the HTML title and saves an `@online` entry. Publisher, author, and publication date are included when advertised. It does not substitute a similarly titled work or guess missing fields. Review the saved entry when the site only provides sparse metadata.

Registry JSON is converted into BibTeX rather than importing a site’s TeX verbatim. This gives Lustrine control over field mapping and escaping. Publisher-provided BibTeX can still be imported as a file. Title-and-source search is useful for proposing candidates, not for silently substituting records when there is no DOI.

Lookup sends the pasted public URL to the site and any identified DOI to the registries. It does not send document text or browser cookies, use an account or API key, execute JavaScript, or open arbitrary local-network targets. Some paywalls, PDF-only links, oversized pages, and sites that block automated requests need a DOI, a `.bib` file, or manual entry instead. An imported LaTeX document still needs a configured bundled bibliography before dragging a new Library entry into it.

A bibliography edited here is limited to 1 MiB per file. BibTeX values are indexed literally: the manager does not expand TeX or resolve macros, cross-references, or inherited metadata in the list. Imported files outside these constraints remain bundled unchanged and can still be extracted with LaTeX ZIP export.

### Sidebar resizing and drag and drop

Drag the divider at the sidebar's right edge to resize it. The outline rows should fill the sidebar width and the root row should start at the top without an inset. In a long outline, scroll the section tree and confirm the Add button stays at the bottom. In light and dark appearance, confirm the active rail icon and selected section row use the same gray highlight. Click the active icon to hide the panel and confirm the rail stays visible. Hover each rail icon with the panel both open and hidden: its tooltip should be centered to the right of that icon. Reopen or switch panels and check that the sidebar keeps its width. Narrow the window and drag the sidebar wider to check that the source editor and preview stay visible. The divider between the editor and preview should still resize those panes without moving the sidebar.

In a project with several sections and nested headings, drag a section row to the top or bottom edge of another row to place it before or after that entire branch. Drop on the center of a row to make it the last child, or on the document root to make it the last top-level section. Check that edge drops show an insertion line and nesting highlights the whole row. Confirm that a collapsed destination opens and the source and all descendants move together. The open editor should stay on the same section. Try dropping onto the dragged row or one of its descendants, or nesting a branch beyond the three heading levels; none should change the document. Use Undo and Redo with the tree focused, then save and reopen the project to check the resulting order.

## Phase 2 review walkthrough

Historical v0.1.0 / Phase 2 review instructions retained for context; use the v0.2.0 walkthrough above for the current release. Use disposable files and a separate `LUSTRINE_DATA_DIR` if you want to test without affecting existing local state. Use only trusted source for preview or PDF export: LuaLaTeX is not sandboxed.

1. **Edit and preview the built-in sample.** Launch and confirm **Editing in place** is an unsaved draft. Click **Start live**, change `careful` to `precise` in the first block, and check that the preview updates. Move to page two, zoom, and pause/restart. The sample is initially trusted, but does not typeset at launch.
2. **Create and edit a project.** Choose **File → New Project** for a blank paragraph. Change title, author, page preset or size, then add a heading and a math block (no outer display delimiters). Use **Undo** and **Redo** across changes. Check that the old preview is cleared and that **Start live** prompts for trust; cancel first, then confirm if you trust the source.
3. **Save, reopen, and check portability.** Save to a fresh `.lus` path. With the caret in the editor, make an edit and press **Cmd+S**; check that the text area and buttons don’t flash and typing can continue. Repeat with the **Save** button. Close and relaunch, then reopen from **Recent projects** or **Open Project…**. Compare the content and settings. Open a filesystem copy of the one `.lus` file from another folder; it needs no accompanying database. With a disposable file, try saving after its on-disk contents have changed: **Save** should decline and **Save As…** to a fresh path should keep the edits. **Save As…** must refuse an existing destination.
4. **Recover without overwriting.** Edit the named project without saving and wait for **Recovery draft saved**. Close and relaunch using the same data directory. Reopen the named file to check it still has the last explicit save, then open the entry under **Recovery drafts**. It should contain the edits as an unsaved copy, with its own preview trust prompt. Save it to a new name if desired. Discarding the original recovery entry removes only the snapshot.
5. **Export generated source and PDF.** Use the built-in sample (relaunch to return to it), or a trusted project with known content. With preview paused or never started, choose **File → Export LaTeX…** and **Export PDF…** to fresh paths. Check the `.tex` file contains the generated preamble and document content, and open the PDF to inspect the expected pages, text and equation. Cancel one PDF warning, then retry and confirm; a new attempt should warn even if preview was trusted. Try the same destination again with a disposable export: neither export should overwrite it, even if the native picker offers replacement.
