# Development

## macOS setup

The application targets Apple Silicon macOS. Install stable Rust (including `rustfmt` and `clippy`) and Apple's Command Line Tools if needed:

```sh
xcode-select --install
rustup toolchain install stable --component rustfmt --component clippy
```

Launch with `cargo run --locked` from the repository root. Editing, saving/opening `.lus` projects, and writing `.tex` exports do not need a TeX installation. SQLite is bundled through `rusqlite`; no separate SQLite install is needed.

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

The standard tests exercise the model, schema migration, atomic/no-clobber writes, recovery, named save/reopen, and stale preview event rejection without external TeX tools. With rtex, TeX Live, and Ghostscript configured, run the real-engine opt-in suite:

```sh
cargo test --locked -- --ignored --skip real_rtex_typing_pipeline --test-threads=2
```

This suite covers real rtex rendering and updates, fallback, and the structured sample in the workspace. It also checks the workspace’s preview-independent `.tex` and PDF export workflow and runs `real_lualatex_export` to check two-pass reference resolution and preservation of an existing PDF when compilation fails. To run just that test on Unix with TeX Live (no rtex or Ghostscript required):

```sh
cargo test --locked real_lualatex_export -- --ignored
```

Use the walkthrough below to inspect the exported PDF visually. Run the [v0.0.3 timing benchmark](performance.md#lustrine-live-preview-pipeline-v003-follow-up) separately, without competing tests, when comparing historical results. Record actual check results and platform limitations in [Status](status.md). These commands are verification steps, not a pass report or approval to start v0.2.0.

## Phase 2 review walkthrough

Use disposable files and a separate `LUSTRINE_DATA_DIR` if you want to test without affecting existing local state. Use only trusted source for preview or PDF export: LuaLaTeX is not sandboxed.

1. **Edit and preview the built-in sample.** Launch and confirm **Editing in place** is an unsaved draft. Click **Start live**, change `careful` to `precise` in the first block, and check that the preview updates. Move to page two, zoom, and pause/restart. The sample is initially trusted, but does not typeset at launch.
2. **Create and edit a project.** Choose **File → New Project** for a blank paragraph. Change title, author, page preset or size, then add a heading and a math block (no outer display delimiters). Use **Undo** and **Redo** across changes. Check that the old preview is cleared and that **Start live** prompts for trust; cancel first, then confirm if you trust the source.
3. **Save, reopen, and check portability.** Save to a fresh `.lus` path. With the caret in the editor, make an edit and press **Cmd+S**; check that the text area and buttons don’t flash and typing can continue. Repeat with the **Save** button. Close and relaunch, then reopen from **Recent projects** or **Open Project…**. Compare the content and settings. Open a filesystem copy of the one `.lus` file from another folder; it needs no accompanying database. With a disposable file, try saving after its on-disk contents have changed: **Save** should decline and **Save As…** to a fresh path should keep the edits. **Save As…** must refuse an existing destination.
4. **Recover without overwriting.** Edit the named project without saving and wait for **Recovery draft saved**. Close and relaunch using the same data directory. Reopen the named file to check it still has the last explicit save, then open the entry under **Recovery drafts**. It should contain the edits as an unsaved copy, with its own preview trust prompt. Save it to a new name if desired. Discarding the original recovery entry removes only the snapshot.
5. **Export generated source and PDF.** Use the built-in sample (relaunch to return to it), or a trusted project with known content. With preview paused or never started, choose **File → Export LaTeX…** and **Export PDF…** to fresh paths. Check the `.tex` file contains the generated preamble and document content, and open the PDF to inspect the expected pages, text and equation. Cancel one PDF warning, then retry and confirm; a new attempt should warn even if preview was trusted. Try the same destination again with a disposable export: neither export should overwrite it, even if the native picker offers replacement.
