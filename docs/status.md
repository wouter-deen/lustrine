# Status

## Preview reverse search

- Double-clicking a word in a natively rendered preview page now opens the owning section in the source editor and places the cursor at the **end of the double-clicked word**. The page hit-test mirrors paint order (provisional overlays first, then rows topmost-first, skipping unit-less furniture) and reports the row's rtex capture unit plus the word under the cursor: glyph records carry their character code and advance width, so word runs split at inter-word gaps (beyond 0.15 em) and ligatures, dashes, and quotes map back to their LaTeX source forms (`fi`, `--`, `''`). The live dialogue answers a locate query through rtex's `units` command (installed-layout capture unit → source span, only when the mapping is unambiguous and the unit begins in the entry file) and `spans` command (span → current byte range, whose IDs stay stable across edits that leave the span unchanged), then translates the range out of the shipout-guard prefix. The workspace maps the range through `Document::generate`'s block ranges and places the caret at the end of the word's boundary occurrence nearest the click's progress through the unit's typeset rows (`find_word_caret`), reusing `jump_to_section`; answers are discarded when the document revision changed since the query. Headings open their own section at offset 0; words that do not occur as standalone words (inside commands, math, hyphenation splits) fall back to the span start.
- Limits: PDF-fallback and unavailable pages are not locatable. Units from `\input`-ed files of imported projects, ambiguous multi-unit spans, and generated furniture outside every block (title page, `\printbibliography`, preamble output) do not jump. The unit binding comes from the installed layout, so a page displayed from an older pass than the installed layout can map through newer unit IDs after intervening edits; stale answers are still dropped on revision change. Word detection assumes horizontal text with space-separated words; CJK text, vertical writing, and heavily macro-ized source fall back to the span start.
- On Apple Silicon macOS with rtex 0.0.9 (`.lustrine-tools`) and TeX Live, formatting, strict Clippy, the locked build, and **273 standard tests** passed; the same 3 workspace tests fail on `/var` vs `/private/var` temp-path comparison and fail identically on the clean tree (pre-existing environment failures). The full opt-in real-engine suite (**28 tests**) passed, including `real_rtex_double_click_words_map_to_their_source_end`, which hit-tests a real typeset glyph, detects the word from its character codes, and verifies the caret lands after that word in the source. New standard tests cover word-run detection (gaps, ligatures, quotes, unmappable codes), the word-caret search (boundaries, command names, repeated words, hints), the block-end offset fallback, the row hit-test, and the workspace jump with word and progress hints. Not checked: a manual double-click walkthrough in the running app and other platforms.

## Editor syntax highlighting

- The source editor now highlights LaTeX with the Kit theme's syntax colors in both appearances: commands, brace groups, `%` comments, math delimiters, and section titles take the theme's `keyword`, `function`, `comment`, `string`, `title`, and related colors, while punctuation and operators keep the plain text color. Highlighting comes from gpui-kit's `syntect` feature (bat's syntax collection, which includes LaTeX); the editor already declared the `latex` language, so no editor code changed. The section-name field, document details, and other inputs stay plain. Syntect is line-based: it reparses up to 64 KiB per keystroke, debounces larger sections in the background, and derives fold candidates from braces rather than a syntax tree.
- On Apple Silicon macOS, formatting, strict Clippy, the locked build, and **262 standard tests** passed; the same 3 workspace tests fail on `/var` vs `/private/var` temp-path comparison and fail identically on the clean tree (pre-existing environment failures). A new GPUI test asserts the source editor's `latex` language, that the installed highlighter parses the buffer on first render (brace fold candidates appear only with the feature enabled; the test fails without it), and that both themes resolve the LaTeX highlight names to visible styles distinct from plain text. Token resolution and scope-to-color mapping were also verified against the pinned syntect 5.3.0 / two-face 0.4.5 data outside GPUI, and an isolated eight-second launch stayed up without panics. Not checked: a manual visual walkthrough of the rendered colors in the running app, other platforms, and typing latency on very large sections.

## Section source starts at the first content line

- Imported sections regularly opened with one or several blank first lines: the projected body begins immediately after the heading command's closing brace, so the heading line's trailing newline and any blank lines after the heading became empty editor lines. Section source now drops leading lines that are empty or whitespace-only, so the editor starts at the first content line; the first content line keeps its indentation, and comment or `\label` lines count as content. The trim lives in the shared projection used by both display and the edit no-op comparison, so re-submitting the displayed source changes nothing. Stored blocks and generated source are untouched: an unedited import still generates its original bytes, leading blank lines after headings included, and a first edit stores what the editor displayed. Sections whose immediate body is genuinely empty (a heading directly followed by another heading) still show an empty body.
- Verified against the private AMAS ZIP on Apple Silicon macOS: every content-bearing section's first displayed line is its first content line (text, `\label{...}`, or `% comment`), and the root starts at `\documentclass`. Formatting, strict Clippy, the locked build, and **261 standard tests** passed; the same 3 workspace tests fail on `/var` vs `/private/var` temp-path comparison and fail identically on the clean tree (pre-existing environment failures). New tests cover the trim helper, section projection, and the import flow including source preservation. Not checked: a manual visual walkthrough in the running app.

## Native preview repaint cost on large imports

- Importing a large project (the private 27-page AMAS sample) made the whole application run at about 1 fps. Root cause, confirmed by source reading and measurement: the import's LuaLaTeX/Biber passes take tens of seconds (measured 24.6 s + 32.5 s + 40.5 s to convergence on this host), and while the footer compile spinner animates, GPUI redraws the whole window every frame. Each repaint rebuilt every visible glyph as a vector path and re-binned it into GPUI tiles (measured 49–119 ms per dense 3,000-glyph page per frame in the dev profile), so with one or two pages visible and the CPU busy compiling, the UI thread saturated. Scrolling and typing were slow for the same reason, independent of compilation.
- Glyph marks now paint through `Window::paint_svg`: each distinct outline is rasterized once by resvg at twice the device resolution into GPUI's sprite atlas, keyed by a content hash plus device size, and repaints cost an atlas lookup per glyph. Marks the SVG route cannot express (empty or degenerate bounds, oversized rasters, rasterization errors) fall back to the exact vector path. The dev profile also compiles `gpui-pre` and `gpui-pre-platform` at opt-level 2; both were previously unoptimized under `cargo run`, which dominated all per-frame GPUI work. See [Performance](performance.md#native-preview-repaint-cost) for measurements.
- On Apple Silicon macOS with rtex 0.0.9, TeX Live 2022, and Ghostscript: formatting, strict Clippy, the locked build, and **258 standard tests** passed; 3 workspace tests fail on path comparison (`/var` vs `/private/var` temp symlinks) and fail identically on the clean tree, so they are pre-existing environment failures, not regressions. The private AMAS ZIP re-passed import, `.lus` round-trip, **27/27 native preview pages**, and PDF export (3,471,840 bytes) with the new paint route. New tests cover the SVG geometry mapping (including stretch, slant, and curves), resvg parsing of generated glyph SVGs, and a headless draw harness asserting a dense 3,000-glyph page repaints through the atlas with zero vector fallbacks (2.4 ms/frame steady state measured). Not checked: a pixel-parity comparison against the previous vector output (the headless atlas stores no pixels), a manual visual walkthrough, other platforms, and real-GPU frame rates. Known limits: glyph origins snap to the device pixel grid (at most half a device pixel, the same quantization GPUI applies to all sprites), the first paint of a page rasterizes its distinct glyphs once on the UI thread, and atlas tiles accumulate per window across documents because GPUI exposes no SVG tile eviction.

## Collapsible project history

- The Projects screen shows Recent projects before Recovery drafts. Each section starts with up to five entries, has its own collapse control, and offers Show all / Show fewer when more entries exist. History order, storage, and project actions are unchanged.
- Formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **257 standard tests**, **26 opt-in TeX/preview/export tests**, and the installed completion catalog passed. A GPUI launcher test verifies section order, the five-entry limit, and independent collapse and expansion. An isolated six-second macOS launch initialized history without typesetting. Manual visual review and other platforms were not checked.

## Full-text search, Settings accessibility, and workspace refinements

- Sidebar search now finds titles and LaTeX source across the document root and each section. Explicit accessibility IDs fix a duplicate-node panic when opening Document Settings. On macOS, the sidebar is solid when inactive, fullscreen, or Reduce Transparency is enabled (`#fafbfb` in light mode); active windowed mode uses native blur. Navigation and outline highlights use translucent overlays, icon-only buttons are round, and the project-name menu no longer shows a tooltip.
- Assets defaults to list view, with a grid option and file-type icons or raster thumbnails. Adds use the original filename at the project root; moving an existing asset still accepts a relative path. The six default packages present in a project cannot be unchecked, but remain configurable where supported. Older documents are not backfilled. Opening a saved project immediately starts live preview; LaTeX imports, recovery, and PDF export still confirm independently. Open saved projects only from sources you trust: LuaLaTeX is not sandboxed.
- On Apple Silicon macOS 27.2.1, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **256 standard tests**, **26 opt-in TeX/preview/export tests** (rtex 0.0.9 and TeX Live 2022), and the installed completion catalog passed. A GPUI test build with accessibility forced on reproduced the reported duplicate ID before the fix and opened and edited Settings after it. An isolated six-second `cargo run --locked` initialized project history without starting a typesetting process on the launcher. Screen capture and the native accessibility adapter were unavailable for manual verification, so live appearance, fullscreen transitions, and VoiceOver were not visually or manually checked. Other platforms, network checks, the private AMAS sample, and timing benchmarks were not run.

## Persistent outline and full-width workspace pages

- The sidebar shows project actions and title search, five vertical destinations, and a persistent Outline when expanded. References, Assets, Document Settings, and Packages replace the Source/Preview split in the main area. Returning to Editor restores the selected section and split width. Imported Document Settings explains that layout is managed in LaTeX and links to the entry source. Drag a reference or asset row over Editor, then drop at the Source caret. The light palette uses cool near-white surfaces and a shared translucent selection. Project formats, native menus and material, and typesetting trust prompts are unchanged.
- On Apple Silicon macOS 27.2.1, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **249 standard tests**, **26 opt-in TeX/preview/export tests** (rtex 0.0.9 and TeX Live 2022), and the installed completion catalog passed. GPUI tests covered expanded and compact navigation, retained outline and split width, title search via keyboard, imported settings, and reference/asset drags through Editor. An isolated six-second `cargo run --locked` initialized project history without starting a typesetting process. Screen capture was not authorized, so the visual match, native material, and manual Finder drag were not verified. Other platforms, live network checks, the private AMAS sample, and timing benchmarks were not run.

## Rounded workspace edge, control sizing, and Packages

- The workspace paints its own 20 px rounded left border; the sidebar resize handle keeps its hit area and a hover grip, without a straight line across the corners. Common labeled controls use Kit’s 32 px size, Document Settings aligns its value fields, and focused fields keep a tinted border without the outer ring. **Packages → Enabled** manages document packages and opens the installed inventory; **Packages → Browse** searches and installs from the existing verified TeX Live catalog. Missing-package warnings open Enabled directly. Package persistence and trust behavior are unchanged.
- On Apple Silicon macOS 27.2.1, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **247 standard tests**, **26 opt-in TeX/preview/export tests** (rtex 0.0.9 and TeX Live 2022), the installed completion catalog, and a six-second isolated launch passed. GPUI tests checked rounded border painting, pane resizing, the focused border without a halo, and package controls after catalog failure using fixtures. Screen capture was not authorized; native appearance was not visually checked. No live network catalog installs, other platforms, private AMAS sample, or timing benchmarks were checked.

## Zinc palette, inline titles, and preview footer

- Moved Browse projects, Save and Export into the project-name menu and removed the separate sidebar buttons. Titles show just the name, with an in-place, keyboard-accessible edit state. Both left corners of the opaque workspace are rounded over the sidebar tint. The light sidebar starts from pure white, and the workspace palette uses zinc neutrals. Status is confined to the Preview footer, which shows activity during compilation and the page count when ready instead of rtex latency. Typesetting, storage and trust behavior are unchanged.
- On Apple Silicon macOS 27.2.1, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **246 standard tests**, **26 opt-in TeX/preview/export tests** (rtex 0.0.9 and TeX Live 2022), the installed completion catalog, and a six-second isolated launch passed. GPUI tests checked pane and footer bounds, both rounded corners and their tint paint, compile indicator transitions, and stable title/editor bounds on rename. Screen capture was not authorized; live material and title glyph alignment were not visually verified. Other platforms, network checks, the private AMAS sample, and timing benchmarks were not run.

## Unified sidebar and native action menus

- The workspace no longer has a full-width app toolbar. The left sidebar holds the native window controls, project actions and navigation; Source and Preview start at the top of the opaque writing area. Compact mode retains the same project actions. The sidebar tint is slightly denser and selected rows and navigation buttons use translucent fills. References, Assets, Document settings and Package Store have clearer groupings and guidance. Contextual and action menus use AppKit with bundled icons on macOS and Kit's popup fallback elsewhere.
- On Apple Silicon macOS 27.2.1, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **245 standard tests**, **26 opt-in TeX/preview/export tests** (rtex 0.0.9 and TeX Live 2022), the installed completion catalog, and a six-second isolated launch passed. GPUI tests covered expanded and compact navigation, resized panes, shared translucent selection, popup fallback actions, and icon rendering. Screen capture was not authorized; AppKit menu appearance and live blur were not manually verified. Other platforms, network checks, the private AMAS sample, and timing benchmarks were not run.

## Contextual workspace controls and macOS sidebar material

- The sidebar uses GPUI's AppKit behind-window blur with a tinted sidebar and opaque writing surfaces. Reduce Transparency is checked at launch and again on window activation and appearance changes. Project and section titles only become fields when naming or renaming; Source owns citation insertion, and project actions and Document settings open document details. Context menus expose existing actions on project rows, outline rows, source, preview, references, and assets. Formats, trust prompts, and release gates are unchanged.
- On Apple Silicon macOS 27.2.1, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **244 standard tests**, **26 opt-in TeX/preview/export tests** (rtex 0.0.9 and TeX Live 2022), the installed completion catalog, and a six-second isolated launch passed. GPUI tests covered menu actions, focus and rename, sidebar tint versus opaque content painting, and PDF export confirmation. Screen capture was not authorized; native blur quality, live Reduce Transparency switching, the full manual walkthrough, other platforms, private AMAS sample, network checks, and timing benchmarks were not checked.

## Projects home and workspace redesign

- Startup opens **Projects** with New, Open, Import, recents and recovery. The editable sample is opt-in. The editor's Projects button lets you browse without closing the current document or losing unsaved edits. The native workspace has adaptive light and dark styling, clearer outline and source context, prominent Save and Export actions, and a distinct typeset preview surface. Storage formats, recovery behavior and trust prompts are unchanged; no later release gate was opened.
- On Apple Silicon macOS 27.2.1, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **239 standard tests**, **26 opt-in TeX/preview/export tests** (rtex 0.0.9 and TeX Live 2022), and the installed completion catalog passed. A six-second isolated `cargo run --locked` initialized project history and stayed open without spawning a typesetting process. Automated GPUI checks exercised launcher actions, recovery, draft resume, layout, and selection in both themes. Screen capture was not authorized; the manual visual walkthrough, other platforms, private AMAS sample, network checks, and timing benchmarks were not run.

## Assets and reference drag-and-drop

- Finder file drops onto Assets bundle files without editing source. Finder file drops onto the editor bundle the files and insert LaTeX in one undo step; dragging an existing asset inserts its use without copying it. The editor displays a drop caret for incoming files, existing assets, and reference rows.
- On Apple Silicon macOS 27.2.1, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **237 standard tests**, the opt-in live citation preview regression, and an isolated five-second launch smoke check passed. GPUI tests simulated native file-drop events and verified caret placement, insertion beside Unicode text, and undo. Manual Finder dragging and other platforms were not checked.

## Assets — operator review

- Assets embeds non-BibTeX files in the portable project bundle, with add, preview, replace, move, literal LaTeX usage locations, and warnings for paths not found in the bundle. Moving an asset does not rewrite LaTeX. References continues to manage `.bib` companions. Folder and ZIP regression coverage verifies that assets and references coexist; the native import test adds a file through Assets, removes its original, then checks the saved `.lus`.
- On Apple Silicon macOS 27.2.1, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **236 standard tests**, **26 opt-in real-engine tests**, and an isolated five-second launch smoke check passed. One earlier standard run failed to find `project-history` in the sidebar test; it passed on rerun. The private AMAS sample, manual visual walkthrough, external network tests, benchmarks, and other platforms were not checked in this pass.

## Flower app icon

- Fixed opaque black pixels inside the rounded corners by copying the grayscale mask into the alpha channel explicitly. The macOS icon now uses a separate continuous-corner outline. Unpacked all 10 macOS representations and decoded all 11 Windows and 8 Linux images. On the 128 px macOS and Linux icons, pixels inside the canvas inset but outside the plate now have zero alpha. Formatting, strict Clippy, editor diagnostics, all 233 standard tests, the locked build, and a five-second launch smoke check passed. The live Dock appearance, Windows/Linux launchers, and TeX integration tests were not checked for this icon change.

Regenerated the icons from the square artwork. On macOS, iconutil and ImageMagick decoded all 10 macOS, 11 Windows and 8 Linux images at expected sizes with transparent top-left pixels. Reviewed 16 and 128 px macOS and Linux renders. Editor diagnostics were clean, but formatting flagged src/doi.rs and unrelated References compilation errors in src/workspace/writing_ui.rs blocked strict Clippy, tests, build and launch. Native launcher behavior was not verified.

## Live preview after the first citation

- Attaching a literal library entry now restages an already-running preview without another **Start live** click. A paused or untrusted preview remains paused; raw `.bib` imports and library entries with non-literal content still require trust. The GPUI/rtex regression dropped the first reference into a running document, waited for Biber to produce a resolved bibliography, and verified that dropping a TeX-bearing entry still pauses the worker.
- On Apple Silicon macOS 27.2.1 with rtex 0.0.9 and TeX Live 2022, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **234 standard tests**, **26 opt-in TeX/preview/export tests**, the installed completion catalog, and an isolated launch smoke passed. Both benchmarks passed: 14.75–16.48 s to the first blank frame with `biblatex` (1.15–1.32 s without), and 156/156 fast typing frames at 3.18 ms median pipeline latency. The private AMAS sample, network lookups, manual visual walkthrough, and other platforms were not rerun.

## Paste and drag references — operator review

- Opening References focuses the paste field. A DOI or public page link is saved directly to the Library, or surfaced from the existing offline collection. Dragging the saved row places a citation at the release point and attaches a document copy only when needed. Both changes share one undo step. The [walkthrough](development.md#references-walkthrough) explains the metadata sources and the manual fallback.
- On Apple Silicon macOS 27.2.1 with rtex 0.0.9 and TeX Live 2022, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **233 standard tests**, **25 opt-in TeX/preview/export tests**, and the installed completion catalog passed. The GPUI regression pasted a saved link without networking, dropped beside Unicode and past a line end, and verified undo/redo and reuse of the document copy. Live public checks passed for Crossref, DataCite, a W3C page, and a BBC news article. An isolated launch observed SQLite and rtex.
- Startup and typing benchmarks passed: 12.63–13.22 s to the first blank frame with `biblatex` (1.14–1.17 s without it), and 156/156 fast typing frames at 6.76 ms median pipeline latency. The private AMAS sample, network Package Store catalog, manual visual walkthrough, and other platforms were not checked in this pass.

## References — operator review

- The authorized References checklist is implemented on the writing baseline, without opening the mathematics/styling or Academic Alpha gates. The book icon opens the local Library and Document collections. The [References walkthrough](development.md#references-walkthrough) covers manual and DOI entry, BibTeX import/export, search and type filtering, duplicate detection, attaching library entries, and the searchable citation picker. Native documents generate a BibLaTeX bibliography; imported LaTeX retains its own bibliography configuration.
- On Apple Silicon macOS 27.2.1 with rtex 0.0.9 and TeX Live 2022, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **208 standard tests** and **25 opt-in TeX/preview/export tests** passed. The GPUI test imported a library, attached a document copy, searched and inserted a citation, and reopened a saved `.lus` without the source `.bib`. The live and PDF tests verified resolved native bibliography entries. The installed completion catalog and a live lookup of one public Crossref DOI also passed. An isolated launch observed SQLite and rtex.
- Both timing benchmarks passed: 12.62–17.92 s to the first blank frame with `biblatex` (1.13–1.14 s without it), and 156/156 fast typing frames at 4.17 ms median pipeline latency. The private AMAS sample, network Package Store catalog, manual visual walkthrough, and other platforms were not checked in this pass. No release tag was created.

## v0.2.0 Writing Experience baseline

The Phase 3 writing baseline is described in the [v0.2.0 review walkthrough](development.md#v020-review-walkthrough). The v0.3.0 gate remains closed.

## A4 default for new projects

- New blank projects use the **A4** preset with the same margins as the previous **Letter** default. Saved Letter projects retain their geometry, and both Letter presets remain available.
- On Apple Silicon macOS 27.2.1 with rtex 0.0.9 and TeX Live 2022, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **176 standard tests**, **21 opt-in TeX/preview/export tests**, and the installed completion catalog test passed. The blank first frame took 12.07 s with `biblatex` and 1.12–1.13 s without it; the typing benchmark produced 157/157 fast frames at 3.30 ms median pipeline latency. The eight-second launch smoke observed isolated SQLite state and an rtex child. No manual walkthrough, network catalog test, or other platform check was run.

## Native previews for the AMAS import

- Imported sessions use a local rtex 0.0.9 capture adapter for LuaTeX color-stack commands, actual raster asset paths, and standard unreencoded Type 1 fonts from the active TeX Live map. The renderer draws Computer Modern glyph outlines in their TeX slots. The EPS logo is converted privately; only the logo is rasterized, not its page. The installed rtex and original archive are not changed.
- The private AMAS ZIP passed import, outline, `.lus` save/reopen, **27/27 native preview pages**, and **27-page PDF export** on Apple Silicon macOS 27.2.1 with both TeX Live 2022 and 2026. The test checks the cover image and blue glyphs, and compares reported preview diagnostics and final export log diagnostics against the allowed underfull-box/duplicate-destination categories from the supplied Overleaf log. There were no additional diagnostics in either tested configuration. The layout converged in about 31 seconds on 2026 and 42 seconds on 2022 in the recorded runs. This is a LuaLaTeX feature check, not a pixel comparison against Overleaf's pdfLaTeX output.
- Formatting, `git diff --check`, strict Clippy, editor diagnostics, locked build, **180 standard tests**, **23 opt-in TeX/preview/export tests**, and the installed completion catalog test passed. Both timing benchmarks passed: 12.41–13.39 s to the first blank frame with `biblatex` (1.10–1.33 s without it) and 156/156 fast typing frames at 6.34 ms median pipeline latency. The isolated eight-second launch smoke observed SQLite and the rtex child. No manual visual walkthrough, network catalog test, or cross-platform check was run.

## Structured LaTeX import — AMAS sample

- Literal section headings in the entry and active body `\input` files now become editable native outline entries. The original heading numbering and syntax, bundled files, and trailing document commands survive a `.lus` round-trip. Backup fragments that aren't input do not become sections.
- The supplied private AMAS ZIP exposed two typesetting blockers: LuaLaTeX could not read the binary EPS logo, and the 35-second whole-layout watchdog could expire during successful Biber/LaTeX passes. Trusted builds now convert bundled EPS in temporary storage, wait for progress between preview passes, reuse the versioned preview PDF when necessary, and run Biber on local bundled bibliography files for PDF export. Shell escape remains disabled. The AMAS round-trip test found **eight top-level sections**, including the unnumbered AI statement, nested headings, **27 rendered preview pages**, and a 3,471,839-byte PDF export. Its final rtex layout took about 35 seconds on this machine. The ZIP was not modified or checked in.
- On Apple Silicon macOS 27.2.1 with rtex 0.0.9, TeX Live 2022 and Ghostscript, formatting, strict Clippy, editor diagnostics, `git diff --check`, the locked build, **179 standard tests**, **22 opt-in TeX/preview/export tests**, the separate AMAS test, and the installed completion catalog test passed. Both timing benchmarks passed: 11.91–12.45 s to the first blank frame with `biblatex` (1.11 s without it) and 157/157 fast typing frames at 6.08 ms median pipeline latency. The isolated eight-second launch smoke observed SQLite and the rtex child. No manual picker walkthrough, network catalog test, or cross-platform check was run.

## Import LaTeX projects

- **File → Import LaTeX Project…** opens a folder or ZIP as an unsaved project. The entry file is editable, and unchanged companion files travel with the schema-v2 `.lus`. First Save prompts for a destination without changing the imported files. Imported projects retain the preview and PDF export trust prompts and export their LaTeX as a ZIP. See the [import walkthrough](development.md#importing-a-latex-project) for entry selection and limits. Older builds that predate import reject the new optional bundle field rather than drop its contents.
- On Apple Silicon macOS 27.2.1 with rtex 0.0.9 and TeX Live 2022, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **176 standard tests**, **21 opt-in TeX/preview/export tests**, and the installed completion catalog test passed. The import regressions exercised folder and ZIP round-trips, unsafe path rejection, the simulated picker/trust/Save flow, live preview with an included file, and PDF export with chapter auxiliary files. The first full run missed the `project-history` render bounds in an existing sidebar test; it passed in isolation and in subsequent full runs.
- Both timing benchmarks passed: the blank first frame took 11.91–12.06 s with `biblatex` and 1.11 s without it; the typing benchmark produced 157/157 fast frames at 6.37 ms median pipeline latency. The eight-second `cargo run --locked` smoke observed isolated SQLite state and an rtex child. No manual picker walkthrough, network catalog test, or other platform check was run.

## Fine-grained document settings

- **Page layout** separates paper size, orientation, and four margins from the preset. Margins can be linked; **Advanced…** edits margin-note width. Presets can be restored without changing **Body size**, which now accepts 6–36 pt in a native number input. Invalid numeric edits leave the document unchanged. Committed settings are undoable and travel in `.lus` files and recovery. Untouched presets retain their previous generated source.
- On Apple Silicon macOS 27.2.1 with rtex 0.0.9 and TeX Live 2022, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **171 standard tests**, **19 opt-in TeX/preview/export tests**, and the installed completion catalog test passed. The new regressions covered native settings controls, save/recovery, A4 landscape live preview, and LuaLaTeX page geometry and 13.5 pt body text. An eight-second launch smoke observed isolated SQLite state and the rtex child. No manual visual walkthrough, network catalog test, or other platform check was run.

## Blank-project startup investigation

- The [blank-startup benchmark](performance.md#blank-project-startup) passed twice on Apple M3 Pro/macOS 27.2.1, with rtex 0.0.9 and either TeX Live 2022 or 2026. TeX Live 2022 needed **11.86–12.02 s** for the first native blank frame with defaults, or **1.11 s** with only `biblatex` removed. TeX Live 2026 needed **6.63–7.89 s** with defaults, or **1.36–1.37 s** without `biblatex`. Neither measurement includes screen presentation.
- rtex auto-runs Biber whenever BibLaTeX writes a `.bcf`, even with no references. The 2022 Biber 2.17 binary is Intel-only and extracts its runtime into each session's private temp directory. A standalone `biber --version` took **10.36 s** with a fresh temp directory and **0.67 s** on reuse. A temporary wrapper confirmed that sharing only Biber's extracted runtime across private sessions reduced the second actual preview launch to a **2.45 s** first frame. No app cache, default package, or other runtime behavior was changed.
- Formatting and `git diff --check` passed. A later strict Clippy run was blocked by concurrent document-layout edits (`FontSize::Pt10`/`Pt11`/`Pt12` call sites and settings migration errors); the startup benchmark passed before those edits. The standard test suite and locked build were not rerun past that failure. No manual visual walkthrough or other platform check was run.

## First paragraph in a new section

- rtex can return `NoContext` when the first body paragraph has no captured layout or neighboring paragraph to borrow from. Instead of repeatedly resetting the pass timer, live preview lets the first capture finish and then submits the newest queued revision. A clean superseded capture is used as the new live-patch base under the revision it actually compiled, not the latest source revision. An older frame cannot roll back a newer visible frame.
- The headless GPUI regression creates a new project and section and types `Now we're doing something that actually works.` at 95 ms intervals with a 600 ms pause after `doing`. Before the fix a continuously typed first paragraph waited for a pause; with only the first-capture fix, resuming after the pause reproduced a freeze on the old text because subsequent patches referenced a discarded layout. With both fixes the first live frame arrived at about **1.43 s**, and the final character appeared in a live frame before waiting for a full layout. This is a workspace-frame observation, not a screen-presentation measurement.
- On Apple M3 Pro/macOS 27.2.1 with rtex 0.0.9 and TeX Live 2022, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **168 standard tests**, **17 opt-in TeX/preview/export tests**, and an eight-second launch smoke passed. No manual visual walkthrough, catalog test, or other platform check was run.

## Provisional live paragraph preview

- The preview now keeps an existing, anchored paragraph on one native page responsive when glyph height or line wrapping changes. The footer marks the result provisional until the full layout arrives; stale ink under the new rows is covered in the interim. Exact patches, background pagination, and PDF export are unchanged. Structural edits, stale context, split or off-page placement, and unsupported graphics still require full layout.
- The real-engine regression on Apple M3 Pro/macOS 27.2.1, rtex 0.0.9 and TeX Live 2022 prepared provisional frames for **56/56** edits at about 75 ms intervals, including typing through the wrap and deleting back to one line, with the default packages enabled. Submission to prepared frame was **3.65 ms median / 5.80 ms p95**. The unchanged word-swap benchmark reported **6.17 ms median / 9.51 ms p95**, with 156 of 157 paragraph frames counted during the burst. Neither test timed screen presentation.
- Formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **166 standard tests**, and **16 opt-in TeX/preview/export tests** passed. An eight-second launch smoke observed the rtex child and isolated SQLite initialization. No manual visual walkthrough, catalog test, or other platform check was run.

## Preview timing investigation

- The footer displays rtex’s timing for the current frame: `ParagraphUpdate.timing.total_us` for an accepted live patch, or `LayoutUpdate.wall_ms` for a full layout. The latter replaces the former once the layout arrives; neither number measures keystroke-to-screen latency. No production preview behavior changed.
- The typing benchmark now retains the last converged frame received during the burst, so it no longer waits for that frame a second time at slow edit intervals. It reports rtex’s first and final layout timings separately from submission-to-frame latency.
- On Apple M3 Pro/macOS 27.2.1, rtex 0.0.9 and TeX Live 2022, the two-page Basic-shaping fixture reported **1070 ms** for the initial rtex layout. At 75 ms between edits, **156/156** edits produced a live paragraph frame; median rtex time was **2.21 ms**, and median submission-to-prepared-frame time was **6.12 ms** (p95 **9.70 ms**). The final layout settled **589 ms** after submission, with **179 ms** reported by rtex. At 1000 ms between edits, **12/12** produced a live paragraph frame and a full layout followed each. Median rtex paragraph time was **0.49 ms**.
- Formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **162 standard tests**, and **15 opt-in TeX/preview/export tests** passed on macOS. No keystroke-to-screen measurement, manual visual walkthrough, catalog test, or other platform check was run.

## Character-by-character preview follow-up

- A temporary headless probe appended ` A few more letters now make it wrap onto the next line.` (one character every 75 ms) to `Here is a plain paragraph with enough ordinary words to fill most of the first line.` in a new project with a second paragraph below. On Apple M3 Pro/macOS 27.2.1, rtex 0.0.9 and TeX Live 2022, the space got a live frame, but the following `A` increased the first row's height by about 0.12 pt without changing its baseline or line count. rtex returned a successful live update, which the renderer rejected because its row extents no longer exactly matched the current layout. After wrapping, rtex marked the two-row updates as pagination-stale with approximate placement; the protocol adapter rejected those too.
- The converged preview frame arrived **1.51 s** after the last character with default packages. Removing only `biblatex` in the same probe reduced the wait to **0.56 s**, but the live-patch rejections remained. These are prepared-frame measurements, not screen-presentation timings. The temporary probe and tracing were removed; no runtime behavior changed. The user's project and other platforms were not tested. Formatting, strict Clippy, editor diagnostics, and 162 standard tests passed after the probe was removed.

## Default quotation package

- New blank projects enable `csquotes` and load it before the managed `biblatex` entry. Existing projects keep their package selections, and a literal custom-preamble load still takes precedence.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **162 standard tests**, **15 opt-in TeX/preview/export tests**, the installed completion catalog test, and an eight-second launch smoke test passed. The PDF test compiled `\enquote` using the default package. A project-history UI timing assertion failed on the first standard run and passed on rerun. No manual visual walkthrough, network catalog test, or other platform check was run.

## Installed package scrolling and new-project preview

- **Manage installed…** uses one scrollable list with search and no page controls. **Enabled packages** shows `geometry` as a built-in package for every project; the selected page preset still controls it. **New Project** starts live preview automatically. Opened and recovered projects still require preview trust, and PDF export still asks independently.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **162 standard tests**, **15 opt-in TeX/preview/export tests**, and the installed completion catalog test passed. The GPUI regression scrolled past the previous 20-item limit, checked the locked `geometry` entry, and enabled a filtered package. The real-engine regression rendered a new blank project without a prompt and followed an edit. An eight-second launch smoke observed the rtex child and isolated SQLite initialization. No manual visual walkthrough, network catalog test, or other platform check was run.

## Live preview at launch

- The trusted **Editing in place** sample now starts live preview automatically at application launch. File opens and recovery still ask for trust, and new blank projects still use **Start live**.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **161 standard tests**, **14 opt-in TeX/preview/export tests**, and the installed completion catalog test passed. The startup regression rendered two pages without interaction, followed edits, and verified that **Pause** stopped the engine. An eight-second launch smoke test observed the rtex child process and isolated SQLite initialization. A project-history UI timing assertion failed on the first standard run and passed on rerun. No manual visual walkthrough, network catalog test, or other platform check was run.

## English Babel and Letter defaults

- New blank projects load `\usepackage[english]{babel}` and use Letter paper with 2 cm top and bottom margins, 3 cm side margins, and a 1.75 cm margin-note width. Existing projects keep their page and package settings; **Letter (1 in)** retains the previous layout.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **162 standard tests**, **14 opt-in TeX/preview/export tests**, the installed completion catalog test, and an eight-second launch smoke test passed. Tests checked the exact generated defaults and confirmed that an existing Letter project still uses its one-inch margins. No manual visual walkthrough or other platform check was run.

## Plain installed-package list

- **Manage installed…** uses plain checkbox rows without individual backgrounds. Package cards in Settings and the Package Store are unchanged. Extra row status remains available on hover and to screen readers.
- On Apple Silicon macOS, the picker regression, **161 standard tests**, **14 opt-in TeX/preview/export tests**, the installed completion catalog test, strict Clippy, formatting, `git diff --check`, editor diagnostics, the locked build, and an eight-second launch smoke test passed. No manual visual walkthrough or other platform check was run.

## Enabled-package settings and installed picker

- Settings lists only packages enabled for the current document, retaining missing and suspended entries so their status is visible. **Manage installed…** opens a searchable dialog with checkboxes; its search is focused on open. Checking or unchecking updates the document immediately and remains undoable. Package rows now use separate tinted cards instead of horizontal rules in Settings, the picker, and the Package Store.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **161 standard tests**, **14 opt-in TeX/preview/export tests**, and the installed completion catalog test passed. The headless GPUI test checked the focused search, filtering, the locked built-in package, enabling from the picker, configuring, and unchecking in Settings. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough or other platform check was run.

## Live preview on project open

- Opening from the file picker, recents, or recovery now asks for preview trust immediately. Confirming starts live preview; canceling leaves it stopped with **Start live** available. New blank projects still start only on request. PDF export retains its independent prompt.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **161 standard tests**, **14 opt-in TeX/preview/export tests**, and the installed completion catalog test passed. The new real-engine test rendered both pages after confirming a recent project's prompt. The first launch smoke attempt exited cleanly before eight seconds; the retry stayed open for eight seconds and initialized isolated SQLite state. No manual visual walkthrough, network catalog test, or other platform check was run.

## New-project packages and dialog motion

- New blank projects manage `amsmath`, `biblatex` with `sorting=none`, `graphicx`, and `hyperref` with `colorlinks=true,allcolors=blue`. Existing projects keep their package settings. Managed and content-required `amsmath` loads precede `unicode-math`; BibLaTeX and Hyperref options can be changed in Settings. Package configuration dialogs no longer animate in or out.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **160 standard tests**, **13 opt-in TeX/preview/export tests**, and the installed completion catalog test passed. The real preview and PDF export tests loaded the new defaults. An initial standard run hit a project-history UI timing assertion that passed on rerun. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough or other platform check was run.

## Package Store search and older TeX Live releases

- The store opens with a search field. Typing loads the catalog and filters results by name or description; Return retries or refreshes. If the configured mirror is for a newer release, Lustrine looks up the installed release’s verified historic archive without changing the saved mirror. The install confirmation identifies the archive when used, and installation stays tied to the same TeX tree and repository source.
- On Apple Silicon macOS, the catalog test passed with the default TeX Live 2022 install (**7,871 archive entries**) and with TeX Live 2026 (**8,330 entries** from the configured repository). Formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **159 standard tests**, **13 opt-in TeX/preview/export tests**, and the installed completion catalog test passed. Headless GPUI covered search and retry; the install command was tested with a fixture. An eight-second launch smoke test initialized isolated SQLite state. No live package install, manual visual walkthrough, or other platform check was run.

## Package names and configuration dialog

- Settings displays package names without `.sty` suffixes, including **Hyperref**. **Configure…** opens a Kit dialog instead of expanding the list row. Changes remain immediate and undoable. Search still accepts a `.sty` filename.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **158 standard tests**, **13 opt-in TeX/preview/export tests**, and the installed completion catalog test passed. The headless GPUI test exercised opening the dialog, editing an option, and closing with **Done**. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough or other platform check was run.

## Package Store and document package settings

- The third rail tab browses and installs from the selected TeX Live repository after confirmation. Settings lists locally discoverable `.sty` files, manages per-document packages, and provides visual options for `xcolor`, `microtype`, and `hyperref`. Managed settings are undoable, persist in project and recovery files, and drive preview and export. The app warns about missing packages and suspends conflicting managed loads without rewriting the custom preamble.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **157 standard tests**, **13 opt-in TeX/preview/export tests**, and the installed completion catalog test passed. The verified network catalog test passed with TeX Live 2026. The default TeX Live 2022 install detected a release mismatch against the current mirror. Install confirmation/cancellation and a test package-manager command were covered without modifying the host's read-only TeX trees. No live install, manual visual walkthrough, or other platform check was run. An eight-second launch smoke test initialized isolated SQLite state.

## Full-width outline and background menu

- Outline rows fill the sidebar and start flush at the top. The Add button remains in its padded footer. Right-clicking empty outline space offers **Add section**, which adds a top-level section regardless of the current selection. Row menus still target the clicked row.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **138 standard tests**, the opt-in installed catalog test, and **10 opt-in real-engine/export tests** passed. Headless GPUI tests covered full-width geometry after resizing, top-level creation from the background menu, and naming focus. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough or other platforms were tested.

## Outline footer and selection highlight

- The Add button stays at the bottom of the outline while the tree scrolls. The active rail icon and selected tree row share one gray theme color in both light and dark appearance. Headless GPUI tests verified the fixed button position and painted selection colors.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **137 standard tests**, the opt-in installed catalog test, and **10 opt-in real-engine/export tests** passed. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough, live system appearance switch, or other platforms were tested.

## Sidebar tooltips

- Both rail tooltips are centered to the right of their icons. A headless regression test verified the painted positions at the minimum window width with the panel open and collapsed.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **135 standard tests**, the opt-in installed catalog test, and **10 opt-in real-engine/export tests** passed. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough or other platforms were tested.

## Sidebar outline icon

- The outline button uses Lucide `FileText`, included in GPUI Kit's default bundle. A regression test loads both configured rail icons from that bundle and checks that GPUI rasterizes each to a non-blank image.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **134 standard tests**, the opt-in installed catalog test, and **10 opt-in real-engine/export tests** passed. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough or other platforms were tested.

## Sidebar navigation and document settings

- The icon rail stays visible when the resizable panel is collapsed. It switches between the section outline and the existing page preset and font size, shown as labeled dropdown rows. New/Open remain in the File menu; Details still edits author and custom preamble. There are no new settings or project schema changes.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **133 standard tests**, the opt-in installed catalog test, and **10 opt-in real-engine/export tests** passed. Headless GPUI tests covered panel switching without changing the open section, collapse/reopen, pane minimum widths, settings changes in generated LaTeX, and undo/redo. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough, other platforms, or timing benchmark were run.

## Resizable sidebar

- Drag the sidebar's right edge to resize it. Hiding and reopening the sidebar keeps its chosen width, and the editor–preview divider still adjusts those two panes independently. The sidebar is capped on narrow windows so both writing panes stay visible.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **131 standard tests**, the opt-in installed catalog test, and **10 opt-in real-engine/export tests** passed. Headless GPUI tests covered divider dragging, tree width, width restoration after toggling, and pane minimums. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough, other platforms, or timing benchmark were run.

## Sidebar section drag and drop

- GPUI Kit tree rows accept drops before, inside, or after a section; the document root accepts new top-level children. Moves keep source, descendants, and block IDs together, update heading levels as needed, and are a single undoable edit. Invalid and no-op drops leave the document unchanged.
- The drag preview stays below and to the right of the cursor, with its top-left corner at the pointer regardless of where the row was grabbed.
- A valid nesting drop highlights the whole row without enlarging the center drop zone. Edge drops still use insertion lines.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **130 standard tests**, the opt-in installed catalog test, and **10 opt-in real-engine/export tests** passed. Headless GPUI tests covered the painted full-row highlight, preview geometry across grab points and title lengths, edge drops, nesting into a collapsed destination, root promotion, invalid drops, stale drags after reopening, and keyboard undo/redo. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough, other platforms, or timing benchmark were run.

## LaTeX argument and environment completion

- Common commands with known required groups now insert braces and position the caret in the first group. `\end` opens environment choices without generating a block. Renaming a `\begin{…}` through completion updates the existing literal closer in the same section without rewriting the body; a new opener still gets a new block. Headless editor tests covered same-line and multiline renames, nested tags, caret placement, and undo/redo.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **126 standard tests**, the opt-in installed catalog test, and **10 opt-in real-engine/export tests** passed. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough, other platforms, or timing benchmark were run.

## LaTeX environment blocks

- Accepting `\begin` inserts the argument braces and opens the environment menu inside them. Accepting an environment name inserts a matching `\end{…}` and puts the caret on the indented body line. Completing `\end{…}` remains a single-command edit. Headless editor tests covered keyboard acceptance, the caret, project-defined environment names, and undo/redo.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, the locked build, **120 standard tests**, the opt-in installed catalog test, and **10 opt-in real-engine/export tests** passed. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough, other platforms, or timing benchmark were run.

## Sidebar section context menus

- Right-click the document root to add a section, or right-click a section to add its next supported child level or remove it. Removal confirms before deleting the section, its source, and its descendants. It is a single undoable edit and opens the surviving parent (or document root) if the active section was removed. The existing Add button remains available.
- On Apple Silicon macOS, formatting, `git diff --check`, strict Clippy, editor diagnostics, and the locked build passed. **118 standard tests**, the opt-in installed catalog test, and **10 opt-in real-engine/export tests** passed. Headless UI tests exercised the right-click menus, focus, cancellation, branch removal, and undo/redo. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough, other platforms, or timing benchmark were run.

## Wider LaTeX completion menu

- The source editor raises Kit’s completion menu width limit from 320 to 440 px, subject to the available space. The wrapping regression still passes. A new test confirms that `\newpage` is offered for `\newpag` and is omitted once fully typed, while longer matches remain.
- On Apple Silicon macOS, formatting, Clippy, editor diagnostics, the locked build, **116 standard tests**, the opt-in installed catalog test, and **10 opt-in real-engine/export tests** passed. An eight-second launch smoke test passed; the wider menu was not manually inspected.

## Package labels and Backspace in LaTeX completion

- Installed suggestions show package names instead of filenames. Literal inputs are matched against the installed index to identify helper ownership; shared or unresolved helpers do not get a guessed package label. Package labels do not load packages or change the preamble.
- Backspace refreshes an open menu for the shorter prefix, including `\textb` → `\text` with longer suggestions still available. Removing the command prefix closes the menu, and a Backspace after Escape does not reopen it. The editor wrapping regression still passes.
- On Apple Silicon macOS, formatting, `git diff --check`, locked check, strict Clippy, editor diagnostics, the development build, **115 standard tests**, the **installed-TeX catalog test**, and **10 opt-in real-engine/export tests** passed. An eight-second launch smoke test initialized isolated SQLite state. No manual visual or physical IME walkthrough was run.

## Installed and project LaTeX completions

- The completion menu merges built-in entries with literal declarations indexed from installed TeX sources, the custom preamble, and document sections. Tests confirmed real TeX primitives and declarations from xcolor, booktabs, unicode-math, TikZ, and siunitx on this host. Completion does not execute TeX or load packages. Computed names and exact TeX scope are not resolved.
- Opening the menu previously reduced the text width by 6 px in Kit’s editor row. The popup now leaves the editor width, wrap rows, and caret position unchanged; the GPUI regression checks them with the same source before, during, and after the popup.
- On Apple Silicon macOS, formatting, `git diff --check`, locked check, strict Clippy, editor diagnostics, and the development build passed. **114 standard tests**, the **installed-TeX catalog test**, and **10 opt-in real-engine/export tests** passed. An eight-second launch smoke test initialized isolated SQLite state. No manual visual walkthrough, other platforms, or historical timing benchmark were run.

## LaTeX autocomplete follow-up (initial built-in catalog)

- The source pane uses Kit’s caret-anchored completion menu for a built-in catalog of case-sensitive LaTeX commands and `\begin{…}` / `\end{…}` environment names. No language server, TeX installation, or network access is needed for suggestions. Completion edits follow the existing section history and persistence path.
- On Apple Silicon macOS, formatting, `git diff --check`, locked check, strict Clippy, editor diagnostics, the development build, **104 standard tests**, and **10 opt-in real-engine/export tests** passed. Six new tests cover matching, Unicode-safe replacements, environment braces, keyboard acceptance and dismissal, moving focus out of the editor, and undo/redo.
- `cargo run --locked` stayed up for an eight-second smoke test and initialized isolated SQLite state. No manual visual walkthrough, other platforms, or historical timing benchmark were run.

## Section-scoped LaTeX source follow-up

- One numbered Kit editor shows only the selected section’s LaTeX body; a separate one-line field names it. Tests cover new nested items, section/source isolation, queued edits during navigation, collapse without closing the editor, Unicode editing, and shared undo/redo. Unchanged legacy source projections preserve the original project representation. Recents and recovery are under Project history, not in the sidebar.
- Formatting, locked check, strict Clippy, editor diagnostics, and the development build passed on Apple Silicon macOS. **98 standard tests** and **10 opt-in real-engine/export tests** passed. The rtex workspace test rendered a source edit and typed `\textbf{…}` in the native preview. `cargo run --locked` initialized isolated SQLite state and exposed an on-screen window during the eight-second smoke test.
- The window synchronizes Kit’s default theme to system appearance at launch and on appearance changes. A live appearance switch and a manual visual walkthrough were not performed. Other platforms and the historical benchmark were not retested.

## Section tree and stock editor follow-up (superseded UI)

- The workspace uses the default Kit appearance. Each block has Kit’s stock code-editor gutter and line numbers. Geometry tests verify wrapped-row sizing, internal scrolling at the long-card cap, and that the document scrollbar overlay remains attached to the fixed viewport while cards scroll beneath it.
- The sidebar uses Kit’s tree, with the document as root and up to three semantic heading levels below it. A click-through test added a section, subsection, subsubsection, and sibling section, then navigated back to the nested editor. The project schema and preview engine are unchanged.
- On Apple Silicon macOS, formatting, locked check, strict Clippy, editor diagnostics, and the development build passed. **120 standard tests** and **10 opt-in real-engine/export tests** passed. `cargo run --locked` initialized isolated SQLite state and exposed an on-screen window during the eight-second smoke test. Verification used GPUI geometry and interaction tests, not a manual visual walkthrough. No other platforms or historical benchmark were retested.

## Stacked block editors follow-up

- Every block now has its own native GPUI Kit `Editor` in a labeled card. Tests verify distinct editor entities, document order and vertical layout, wrapping that grows a card without overlapping the next one, and edits scoped to the clicked card. Cross-card keyboard selection, clipboard, shared undo/redo, and the trusted TeX boundary still pass. Mouse drag selection stays within one card.
- On the same Apple Silicon macOS host, formatting, locked check, strict Clippy, editor diagnostics, the development build, **115 standard tests**, and **10 opt-in real-engine/export tests** passed. `cargo run --locked` initialized isolated SQLite state and exposed an on-screen window in the eight-second smoke test. Screen recording permission was unavailable, so no screenshot or visual walkthrough was verified. The historical benchmark and other platforms were not retested.

## v0.2.0 initial verification

- **Host and checks:** Apple Silicon macOS 27.2.1 (26B131), Rust and Cargo 1.99.0, rtex 0.0.9, LuaHBTeX 1.15.0 / TeX Live 2022 and Ghostscript 9.55.0. Formatting, `git diff --check`, locked workspace check, strict Clippy, editor diagnostics, and the locked development build passed. **112 standard tests** and **10 opt-in real-engine/export tests** passed; the historical typing benchmark was not run. `cargo tree --locked -i gpui-pre` showed one GPUI 0.3.14 backend.
- **Writing:** GPUI tests exercised cross-block selection and plain-text cut/copy/paste, Unicode movement and deletion, marked-text commits, selection direction and caret restoration on undo, grouped typing history, slash menu mouse and keyboard interaction, semantic formatting, reordering, and outline navigation. The save-focus regression and rapid document-switch preview guard still pass.
- **Persistence and typesetting:** Legacy v0/v1 projects and v1 recovery snapshots load; rich v2 projects and recovery round-trip. Tests cover oversized collections, conflicts and interrupted saves, and legacy `.lustrine` names. The real rtex workspace test rendered both pages natively after a text edit and a bold formatting edit. The preview-independent `.tex` and LuaLaTeX PDF export test exercised overlapping marks, inline code, both list kinds, and the PDF trust warning.
- **Independent review:** Review and follow-up exposed whole-buffer and byte-identical IME preedit pitfalls, a prose/TeX boundary that could discard semantics, undo selection mistakes, multicursor gestures and large allocation paths. Regressions cover IME commit preservation and trusted boundaries, coherent undo, and oversized clipboard/model/project inputs. GPT-6 Luna handled scoped implementation, tests and docs; GPT-6.2 Sol handled editor integration, semantic transactions and independent review. No execution budget or model spend was exposed.
- **Limits:** `cargo run --locked` stayed up through an eight-second launch smoke check and initialized an isolated SQLite database. The native window query timed out, so no visual walkthrough or screenshot was verified. Physical IME input, long-document UI performance, optimized builds, and other platforms were not verified. The clipboard exchanges plain text, not semantic formatting; the existing LuaLaTeX trust boundary is unchanged. Equation tooling, themes, and view modes remain outside this release.

## v0.1.0 Document Foundation (historical)

The operator approved v0.0.3 and authorized Phase 2. The historical v0.1.0 review build was based on `1662799`.

### Phase 2 review walkthrough

Run `cargo run --locked` and follow the [Phase 2 walkthrough](development.md#phase-2-review-walkthrough). Review editing, named save/close/reopen, recovery as an unsaved copy, switching between projects, and LaTeX/PDF export.

### Phase 2 verification

- **Host and checks:** Apple M3 Pro, macOS 27.2.1 (26B131), Rust and Cargo 1.99.0, rtex 0.0.9, TeX Live 2022 and Ghostscript 9.55. Formatting, workspace check, strict Clippy, editor diagnostics, the development build, **77 standard tests** and **10 opt-in real-engine/export tests** passed. The separate historical typing benchmark was not part of this run.
- **Document and preview:** The GPUI integration edited content, undid and redid changes, saved, closed and reopened the same structured document. Another test rejected queued old-session frames after switching projects. The real rtex workspace test rendered the structured two-page sample as native pages and followed an edit.
- **Persistence:** Tests covered project and SQLite migration, failed and conflicting saves, recovery before a named save can publish, recovery while the file picker is open and on quit, and recovery independent of damaged SQLite. The workspace tests verified new `.lus` saves and reopening, saving `.lustrine` files in place, and Save As from `.lustrine` to `.lus`. An independent review found save and recovery gaps; the fixes were reviewed and the interrupted-save regression passed.
- **File menu:** Reproduced the missing Open dialog through GPUI’s active-window menu dispatch. After deferring workspace commands until dispatch returns the window, the regression passed for Open, Save As, LaTeX export, PDF export, and the Open shortcut with editor focus.
- **Save flicker follow-up:** The GPUI regression held an in-place save at the commit lock. It reproduced dropped typing before the fix and passed afterward: Cmd+S preserved focus, saved the submitted snapshot, and kept later edits unsaved and recoverable. On the host above, formatting, strict Clippy, editor diagnostics, the build, 78 standard tests, and all 10 opt-in real-engine/export tests passed. The app initialized isolated local state in an eight-second launch smoke check; visual confirmation of the flicker fix remains part of the operator walkthrough.
- **App name:** `NSRunningApplication.localizedName` reported `lustrine` before and `Lustrine` after capitalizing the executable launched by `cargo run --locked`. The Cargo package and project files were unchanged. On the host above, formatting, strict Clippy, editor diagnostics, the build, 78 standard tests, and 10 opt-in real-engine/export tests passed. The Dock label was not visually inspected.
- **Export:** A workspace test exported the generated sample to `.tex` and a real LuaLaTeX PDF with preview off, including cancellation of the PDF warning. The separate LuaLaTeX test verified reference resolution and that compilation failure preserved an existing PDF.
- **Limits:** The app launched and initialized a temporary local data directory in an eight-second startup smoke check. The environment did not expose a visible window for visual inspection; the operator walkthrough, other platforms, and optimized builds were not verified in this pass. LuaLaTeX remains unsandboxed; use only trusted source. Force-quitting before the latest recovery write completes can lose that edit. The save lock does not coordinate with non-Lustrine writers.

### Phase 2 repository layout review

- Kept the single-crate layout and documented module ownership and the Phase 2 exit criteria in tracked files so that the review works without local planning notes. No source or asset moves; the v0.2.0 gate is unchanged.
- On Apple Silicon macOS 27.2.1 (26B131), Rust/Cargo 1.99.0, rtex 0.0.9, TeX Live 2022 and Ghostscript 9.55.0: formatting, strict Clippy, editor diagnostics, the build, 78 standard tests and 10 opt-in real-engine/export tests passed. `cargo tree --locked -i gpui-pre` showed a single GPUI 0.3.14 backend. `cargo run --locked` initialized isolated local state and stayed up through an eight-second smoke check. No visual walkthrough, benchmark or other-platform verification was performed.

## v0.0.3 Real-time Preview (historical)

The following walkthrough and measurements apply to the Phase 1 build, not the current structured editor.

![Lustrine live preview showing both pages of the sample](realtime-preview.png)

Captured from the native GPUI frame. AppKit's traffic lights are outside that frame.

### Phase 1 review walkthrough

1. Close any old Lustrine window. From this checkout run `cargo run --locked`, then click **Start live**. The first compile may take several seconds. The [development setup](development.md) explains how to build rtex on a fresh checkout; the review checkout already contains a local copy.
2. In the first paragraph, change `careful` to `precise`. A geometry-preserving edit can show **Live paragraph** before the full layout arrives. Add or remove a few lines to exercise full reflow.
3. Scroll to page two, change the zoom with **−** / **+**, and drag the split divider. The left-side Kit toggle hides and shows the sidebar without touching the draft.
4. Add an undefined command and wait for a diagnostic. The last usable preview remains visible. Undo the mistake to recover; if the engine exits, start it again. **Pause** stops the session without discarding the draft.
5. With Ghostscript installed, add `\usepackage{xcolor}` and wrap some text in `\textcolor{red}{…}`. With rtex 0.0.9's incomplete color-stack output, the affected page uses the labeled **PDF fallback** rather than guessed colors.

Only typeset trusted LaTeX. Shell escape is disabled and the engine's working directory is temporary, but this is not an OS sandbox. Drafts are not saved. There is no project import, export UI, or persistent document model.

### Phase 1 verification

- **Host:** Apple M3 Pro, macOS 27.2.1 (26B131), Rust and Cargo 1.99.0, single GPUI 0.3.14 backend through GPUI Kit 0.11.0. The v0.0.3 binary opened a 1200 × 760 native window, and the Metal capture showed both native pages. Other platforms were not tested.
- **Checks:** `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked` (30 passed), `cargo build --locked`, and editor diagnostics passed. All eight opt-in integration tests passed with rtex 0.0.9 (`d88a3fd`), TeX Live 2026, and Ghostscript 9.55. They include actual incremental replacement and reuse of the untouched page, a scaled image, error/repair, fallback color and revision refresh, and starting, editing and pausing through the Kit UI.
- **Launcher regression:** Copied the test executable to a separate non-Cargo directory, ran it from another working directory with the engine overrides unset and neither executable on `PATH`, and verified Start live, two pages, editing and Pause. It resolved rtex from `.lustrine-tools` and LuaLaTeX from MacTeX (TeX Live 2022 on this host). The staged rtex tool stays outside `target/` and is not committed.
- **Limits:** Page and paragraph display data are cached in memory. Fast replacement requires current, stable row placements; it waits for full layout when pagination or graphics state changes. The UI virtualizes page drawing; long-document scrolling FPS, memory usage, and visible latency have not been independently measured. Ghostscript is needed only for raster fallback; unsupported pages show diagnostics if fallback cannot produce a current raster.

## App icon assets

The [packaging assets](../logos/README.md) are ready to use. On Apple Silicon macOS, `iconutil` unpacked all 10 macOS representations; ImageMagick decoded those, all 11 Windows ICO frames, and all eight Linux PNGs at the expected sizes with transparent corners. Windows and Linux launcher behavior was not tested.

The unbundled macOS binary sets its Dock icon from the embedded `.icns` after AppKit starts. Bundles that declare an icon keep using their bundle icon. The AppKit decode test passed, and `cargo run --locked` stayed up through a startup smoke check without an icon error. Screen capture was unavailable and the LLDB check timed out, so the Dock appearance was not visually verified. Formatting, strict Clippy, all 33 standard tests, the build, editor diagnostics, and eight opt-in integration tests passed.

## Initial engine-only benchmark

Reproduce with `python3 fixtures/bench-live.py --samples 25`. The script starts a private, persistent rtex session, waits for an exact converged layout, alternates equal-length text in the [one-page fixture](../fixtures/first-typesetting.tex), and matches edit IDs and source revisions. It waits for authoritative layouts between samples. These measurements exclude startup, later full-layout work, and GPUI rendering/presentation.

Apple M3 Pro, macOS 27.2.1, 11 logical CPUs, LuaHBTeX 1.15.0 / TeX Live 2022. Both runs qualified 25/25 fast events.

| Run                             | Send to `ParagraphUpdate`, median / p95 | rtex `timing.total_us`, median / p95 |
| ------------------------------- | --------------------------------------- | ------------------------------------ |
| Initial checkout-local engine   | 2.283 / 3.040 ms                        | 1.011 / 1.061 ms                     |
| Staged `.lustrine-tools` engine | 2.290 / 16.888 ms                       | 1.021 / 1.505 ms                     |

The native two-page capture reported roughly 12 s of cold rtex layout time on this host. Neither the cold sample nor the warm timings are end-to-end UI measurements.

## Performance follow-up

On the two-page sample, the warm prepared-frame median improved from 16.94 ms to 10.23 ms with the same full-shaping fonts, or 7.66 ms with the sample's new Basic shaping. Repeated startup with a populated LuaTeX cache took about 1.15 s versus 9.50 s with a fresh cache per session. See [the pipeline benchmark](performance.md) for reproduction and timing boundaries. Formatting, strict Clippy, 32 standard tests, the build, and eight real integrations passed for the follow-up.

GPT-6 Luna handled scoped fallback, benchmark, and documentation work. GPT-6.2 Sol handled the live transport, renderer, integration and independent review. No execution budget or model spend was exposed.

## Phase 1 exit review

Before the operator authorized Phase 2, the review found that checkout `1662799` demonstrated the Phase 1 native application and rendering proof of concept.

- **Checks rerun:** On Apple M3 Pro/macOS 27.2.1 with rtex 0.0.9, TeX Live 2022 and Ghostscript 9.55, formatting, strict Clippy, 33 standard tests, the build, editor diagnostics, and all eight opt-in integration tests passed. `cargo run --locked` stayed up for an eight-second startup smoke check; no fresh visual walkthrough was performed. Deliberate one-shot dependency failures named the invalid `LUSTRINE_RTEX` override or pointed to the LuaLaTeX setup instructions; the latter did not explicitly identify the bad `RTEX_TEXLIVE_BIN` path.
- **Native rendering:** The live integration verified an edited native paragraph before full-layout reconciliation and reuse of the untouched second page. Independent review reproduced the one-pixel-tolerance match between the v0.0.2 native capture and the standalone LuaLaTeX PDF for the [first-typesetting fixture](../fixtures/README.md). This is historical one-fixture evidence, not an automated parity test or a fresh comparison of the live renderer.
- **Timing:** The separate two-page typing benchmark passed with 156/156 fast frames and a 6.15 ms median / 9.76 ms p95 from edit submission to a prepared frame. The first layout took 1.05 s in that run. This development-build benchmark does not measure screen presentation, scroll FPS, or long-document performance. Those and the broader renderer checks in §15 are not established by this review.
