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

Lustrine finds this checkout's engine even if a launcher uses a custom build directory or doesn't inherit your shell environment. It also recognizes the older `target/realtime-tex` development layout and a staged `rtex/bin/rtex` plus `rtex/share/rtex/tex` inside `.lustrine-tools`. Install MacTeX/TeX Live with `lualatex`, `geometry`, `fontspec`, `unicode-math`, `amsmath`, and Latin Modern Roman and Math. The same TeX installation supports standalone PDF export, which does not require rtex. For preview setup and launch, run:

```sh
.lustrine-tools/realtime-tex/target/release/rtex doctor
cargo run --locked
```

If you run outside the build checkout and its local engine isn't available, put rtex on `PATH` or set `LUSTRINE_RTEX` to its absolute path. Resolution order is `LUSTRINE_RTEX`, checkout-local engine, then `PATH`. For preview and PDF export, set `RTEX_TEXLIVE_BIN` to the TeX Live binary directory containing `lualatex`. When unset, Lustrine uses `PATH` and falls back to MacTeX's `/Library/TeX/texbin` on macOS. PDF export rejects an empty or invalid explicit override rather than falling back. `RTEX_TEXDIR` locates **rtex's** `tex/` support files only. Ghostscript is optional for preview fallback and required by the fallback/rasterization tests; `LUSTRINE_GS` can select an absolute executable path. It is not required for PDF export.

### LuaTeX font cache

The first run for a TeX installation can take several seconds while LuaTeX indexes fonts. For live preview, Lustrine reuses only `TEXMFCACHE` under `.lustrine-tools/cache/`, separately for each resolved TeX installation; the compilation working directory, `TMPDIR`, and `TEXMFVAR` remain temporary and private to each session. Set `LUSTRINE_TEX_CACHE=off` to diagnose a preview cache issue or measure a genuinely cold run. PDF export uses its own temporary cache. Lustrine does not modify MacTeX's configuration.

### Local state for review

On macOS, recents and recovery live under `~/Library/Application Support/Lustrine/` in `state.sqlite3` and `recovery/`, respectively. Set `LUSTRINE_DATA_DIR` to a separate writable directory for a clean review without changing your usual recents or drafts. Reuse that directory across launches when checking recovery. New `.lus` files go wherever you choose in the save picker. Open an existing `.lustrine` file as before; **Save** preserves its path, and **Save As…** writes a `.lus` copy.

## Checks

From the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
cargo run --locked
```

The standard tests cover model and writing-edit paths, including Unicode/selection/clipboard handling, slash formatting, and shared undo/redo, as well as schema migration, atomic/no-clobber writes, recovery, named save/reopen, and stale preview event rejection without external TeX tools. With rtex, TeX Live, and Ghostscript configured, run the real-engine opt-in suite:

```sh
cargo test --locked -- --ignored --skip real_rtex_typing_pipeline --test-threads=2
```

This suite covers real rtex rendering and updates, fallback, and the structured sample in the workspace. It also checks the workspace’s preview-independent `.tex` and PDF export workflow and runs `real_lualatex_export` to check two-pass reference resolution and preservation of an existing PDF when compilation fails. To run just that test on Unix with TeX Live (no rtex or Ghostscript required):

```sh
cargo test --locked real_lualatex_export -- --ignored
```

Use the [v0.2.0 review walkthrough](#v020-review-walkthrough) to inspect the current writing experience and preview. Run the [v0.0.3 timing benchmark](performance.md#lustrine-live-preview-pipeline-v003-follow-up) separately, without competing tests, when comparing historical results. Record actual check results and platform limitations in [Status](status.md); this document makes no claim that the checks or walkthrough were run. Passing checks alone does not authorize v0.3.0.

## v0.2.0 review walkthrough

This is a test plan, not a verification report. Use disposable files and a separate `LUSTRINE_DATA_DIR` if you want to avoid affecting existing local state. Use only source you trust for preview or PDF export: LuaLaTeX is not sandboxed.

1. **Check the default editor and scrollbars.** Launch the unsaved **Editing in place** sample. Cards should have Kit's default editor appearance and numbered gutter, with a type label above each editor. Wrap a short paragraph, then make it longer than 20 display rows. The card should grow to fit, then scroll internally at the cap; the document scrollbar should stay at the right edge of the editor pane as you scroll between cards. Open **Details**, then return to writing.
2. **Build a section tree.** Create a blank project. With the document root selected, click **Add section**, then name the focused heading. Select the new section and choose **Add subsection**, then repeat with **Add subsubsection**. Check indentation, expansion, and navigation, then select the root to add a sibling section. The toolbar and `/` commands still change block types; verify that changes to section headings appear in the tree.
3. **Format, navigate, select, and use the clipboard.** Select prose and try Cmd+B, Cmd+I, and Cmd+Shift+C. Type and move the caret around multibyte Unicode text. Use keyboard boundary navigation, Shift+arrows across blocks, and select-all; then copy and paste plain text across block boundaries. Mouse dragging selects within a card; use the keyboard to select across cards. Do not expect rich-text clipboard interoperability.
4. **Check grouped history and reordering.** Type a short run of characters without a pause and undo once; check that the typing run is grouped. Make a separate formatting or block change and check it remains a separate history step. Select a block and use Option+Shift+Up/Down to reorder it; verify the text, marks, and outline stay with the block as applicable.
5. **Check project and legacy-format compatibility.** Save a new project as `.lus`, close and reopen it, and compare content, marks, block types, metadata, and settings. With disposable copies, open a legacy flat-v0 or envelope-v1 project and a v1 recovery snapshot, then save and confirm new project/recovery writes use v2. Open an existing `.lustrine` file, save at its original path, and use **Save As…** for a `.lus` copy. Keep the existing SQLite data in place; it is not part of this format migration.
6. **Check live preview and trust prompts.** With rtex 0.0.9 and LuaLaTeX configured, edit known-safe content and choose **Start live**. Confirm that a new, opened, or recovered document asks before its first preview; cancel should leave preview stopped. Confirm only when the source is trusted. PDF export asks independently each time. Shell escape is disabled, but LuaLaTeX is not sandboxed; do not preview or compile untrusted source.

## Phase 2 review walkthrough

Historical v0.1.0 / Phase 2 review instructions retained for context; use the v0.2.0 walkthrough above for the current release. Use disposable files and a separate `LUSTRINE_DATA_DIR` if you want to test without affecting existing local state. Use only trusted source for preview or PDF export: LuaLaTeX is not sandboxed.

1. **Edit and preview the built-in sample.** Launch and confirm **Editing in place** is an unsaved draft. Click **Start live**, change `careful` to `precise` in the first block, and check that the preview updates. Move to page two, zoom, and pause/restart. The sample is initially trusted, but does not typeset at launch.
2. **Create and edit a project.** Choose **File → New Project** for a blank paragraph. Change title, author, page preset or size, then add a heading and a math block (no outer display delimiters). Use **Undo** and **Redo** across changes. Check that the old preview is cleared and that **Start live** prompts for trust; cancel first, then confirm if you trust the source.
3. **Save, reopen, and check portability.** Save to a fresh `.lus` path. With the caret in the editor, make an edit and press **Cmd+S**; check that the text area and buttons don’t flash and typing can continue. Repeat with the **Save** button. Close and relaunch, then reopen from **Recent projects** or **Open Project…**. Compare the content and settings. Open a filesystem copy of the one `.lus` file from another folder; it needs no accompanying database. With a disposable file, try saving after its on-disk contents have changed: **Save** should decline and **Save As…** to a fresh path should keep the edits. **Save As…** must refuse an existing destination.
4. **Recover without overwriting.** Edit the named project without saving and wait for **Recovery draft saved**. Close and relaunch using the same data directory. Reopen the named file to check it still has the last explicit save, then open the entry under **Recovery drafts**. It should contain the edits as an unsaved copy, with its own preview trust prompt. Save it to a new name if desired. Discarding the original recovery entry removes only the snapshot.
5. **Export generated source and PDF.** Use the built-in sample (relaunch to return to it), or a trusted project with known content. With preview paused or never started, choose **File → Export LaTeX…** and **Export PDF…** to fresh paths. Check the `.tex` file contains the generated preamble and document content, and open the PDF to inspect the expected pages, text and equation. Cancel one PDF warning, then retry and confirm; a new attempt should warn even if preview was trusted. Try the same destination again with a disposable export: neither export should overwrite it, even if the native picker offers replacement.
