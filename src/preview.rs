//! Reconciles rtex output away from the UI thread. The UI receives immutable snapshots.
use std::{collections::BTreeMap, sync::Arc};

use gpui_kit::RenderImage;
use serde_json::Value;
use tokio::sync::{mpsc, watch};

use crate::{
    engine::{self, LiveEvent, LiveFragment, LivePage, LocateQuery, Located, Source},
    latex_project::Bundle,
    pdf,
    preview_cache::{AssetMemo, Cache as DiskCache, CachedPage, CachedPreview},
    render::{FontCache, Page, RowPlacement},
};

const MAX_PAGES: usize = 512;
const MAX_OVERLAYS: usize = 64;

#[derive(Clone)]
pub(crate) struct PreparedPage {
    pub(crate) size: (f32, f32),
    pub(crate) drawing: Drawing,
}

#[derive(Clone)]
pub(crate) enum Drawing {
    Native(Arc<Page>),
    Pdf {
        image: Arc<RenderImage>,
        revision: u64,
    },
    Unavailable(String),
}

pub(crate) struct Frame {
    pub(crate) revision: u64,
    pub(crate) pages: Arc<[PreparedPage]>,
    pub(crate) timing: Timing,
}

pub(crate) enum Timing {
    Layout {
        #[cfg_attr(not(test), allow(dead_code))] // Kept for engine and pipeline measurements.
        wall_ms: u64,
        converged: bool,
    },
    Paragraph {
        #[cfg_attr(not(test), allow(dead_code))] // Kept for engine and pipeline measurements.
        total_us: u64,
        provisional: bool,
        #[cfg(test)]
        compose_us: u64,
    },
}

pub(crate) enum Update {
    Frame(Frame),
    /// A frame re-decoded from the persistent native preview cache. The workspace
    /// applies it only until the live session delivers a frame of its own.
    CachedFrame(Frame),
    Status {
        revision: u64,
        message: String,
    },
    /// Answer to a host locate query, out of band from frames.
    Located {
        id: u64,
        result: Located,
    },
    Stopped(Result<(), String>),
}

#[cfg(test)]
async fn run(updates: watch::Receiver<Source>, output: mpsc::Sender<Update>) -> Result<(), String> {
    run_project(updates, output, None, None, None).await
}

pub(crate) async fn run_project(
    updates: watch::Receiver<Source>,
    output: mpsc::Sender<Update>,
    locate: Option<mpsc::Receiver<LocateQuery>>,
    bundle: Option<&Bundle>,
    disk: Option<&DiskCache>,
) -> Result<(), String> {
    let bundle_digest = bundle.map_or(0, Bundle::cache_digest);
    let (events, rx) = mpsc::channel(8);
    let mut stop = updates.clone();
    let compose = async {
        tokio::select! {
            biased;
            _ = async { while stop.changed().await.is_ok() {} } => Ok(()),
            _ = output.closed() => Ok(()),
            result = compose(rx, updates.clone(), output.clone(), bundle, disk, bundle_digest) => result,
        }
    };
    // Serve a cached preview of the initial source while the live session compiles.
    let publish = async {
        let Some(disk) = disk else {
            return;
        };
        let (revision, key) = {
            let source = updates.borrow();
            (source.revision, DiskCache::key(&source.text, bundle_digest))
        };
        let Some(cached) = disk.load(&key) else {
            return;
        };
        publish_cached(cached, revision, &output).await;
    };
    let (engine, preview, ()) = tokio::join!(
        engine::run_live(updates.clone(), events, locate, bundle),
        compose,
        publish
    );
    preview.and(engine)
}

/// Re-decodes a cached preview into native frames the workspace can show
/// immediately, page one first. Best-effort: any failure simply leaves the
/// live session to fill the preview.
async fn publish_cached(cached: CachedPreview, revision: u64, output: &mpsc::Sender<Update>) {
    let mut fonts = FontCache::default();
    let mut published: Vec<PreparedPage> = Vec::with_capacity(cached.pages.len());
    for page in cached.pages.iter().take(MAX_PAGES) {
        let decoded = serde_json::from_slice(&page.dl)
            .map_err(|error| format!("Invalid cached display list: {error}"))
            .and_then(|dl| Page::decode_cached(dl, &mut fonts));
        let decoded = match decoded {
            Ok(page) => page,
            Err(error) => {
                eprintln!("Lustrine could not decode a cached preview page: {error}");
                // Pages must stay contiguous from page one; stop at the first gap.
                break;
            }
        };
        published.push(PreparedPage {
            size: page.size,
            drawing: Drawing::Native(Arc::new(decoded)),
        });
        if output
            .send(cached_frame(revision, &published))
            .await
            .is_err()
        {
            return;
        }
    }
}

fn cached_frame(revision: u64, pages: &[PreparedPage]) -> Update {
    Update::CachedFrame(Frame {
        revision,
        pages: pages.into(),
        timing: Timing::Layout {
            wall_ms: 0,
            converged: true,
        },
    })
}

#[derive(Default)]
struct Cache {
    base_revision: u64,
    base: Vec<PreparedPage>,
    /// Serialized display lists for base pages, retained only when a disk cache
    /// is configured so a converged layout can be persisted natively.
    json: Vec<Option<Arc<[u8]>>>,
    overlays: BTreeMap<i64, Patch>,
    fonts: FontCache,
    needs_layout_since: Option<u64>,
    retain_json: bool,
}

struct Patch {
    revision: u64,
    dl: Value,
    fragments: Vec<LiveFragment>,
    provisional: bool,
}

/// A published native layout waiting to be persisted once its frame is sent.
struct PendingStore {
    key: String,
    pages: Vec<CachedPage>,
}

struct StagedPatch {
    pages: Vec<(usize, Page)>,
    provisional: bool,
}

async fn compose(
    mut events: mpsc::Receiver<LiveEvent>,
    latest: watch::Receiver<Source>,
    output: mpsc::Sender<Update>,
    bundle: Option<&Bundle>,
    disk: Option<&DiskCache>,
    bundle_digest: u64,
) -> Result<(), String> {
    let mut cache = Cache {
        retain_json: disk.is_some(),
        ..Cache::default()
    };
    let mut asset_memo = AssetMemo::default();
    let mut pdf_attempt = None;
    while let Some(event) = events.recv().await {
        let requested_revision = latest.borrow().revision;
        let mut pending_store: Option<PendingStore> = None;
        let update = match event {
            LiveEvent::Edit {
                revision,
                touched,
                structural,
            } => {
                cache.invalidate(revision, &touched, structural);
                continue;
            }
            LiveEvent::Layout {
                revision,
                page_count,
                pages,
                pdf,
                wall_ms,
                converged,
            } => {
                cache
                    .layout(revision, page_count, pages, pdf.as_deref())
                    .await?;
                // Persist the latest published native layout for the next open,
                // keyed by the exact source it rendered. Provisional layouts count:
                // they are what the user sees, and waiting for convergence would
                // leave large documents uncached when they close early. Re-read the
                // watch: layout awaited decoding.
                if disk.is_some() {
                    let source = latest.borrow();
                    if source.revision == revision
                        && let Some(pages) = cache.native_pages()
                    {
                        pending_store = Some(PendingStore {
                            key: DiskCache::key(&source.text, bundle_digest),
                            pages,
                        });
                    }
                }
                if converged
                    && pdf.is_none()
                    && pdf_attempt != Some(revision)
                    && cache.base.iter().any(|page| page.needs_pdf(revision))
                {
                    let mut changed = latest.clone();
                    let text = {
                        let source = changed.borrow_and_update();
                        (source.revision == revision).then(|| source.text.clone())
                    };
                    if let Some(text) = text {
                        pdf_attempt = Some(revision);
                        let (pages, patched) = cache.snapshot();
                        if output
                            .send(Update::Frame(Frame {
                                revision: patched.unwrap_or(revision),
                                pages: pages.into(),
                                timing: Timing::Layout {
                                    wall_ms,
                                    converged: false,
                                },
                            }))
                            .await
                            .is_err()
                        {
                            break;
                        }
                        let rasterizer = pdf::find_ghostscript();
                        let fallback = async {
                            rasterizer?;
                            engine::fallback_pdf(&text, bundle).await
                        };
                        tokio::select! {
                            biased;
                            _ = changed.changed() => continue,
                            result = fallback => cache.recover_unavailable_pages(result).await,
                        }
                    }
                }
                let (pages, patched) = cache.snapshot();
                // An older full layout is allowed to supply unmodified pages, but must not
                // erase a still-applicable younger live overlay or claim to be up to date.
                Update::Frame(Frame {
                    revision: patched.unwrap_or(revision),
                    pages: pages.into(),
                    timing: Timing::Layout {
                        wall_ms,
                        converged: converged && patched.is_none(),
                    },
                })
            }
            LiveEvent::Paragraph {
                revision,
                unit,
                dl,
                fragments,
                total_us,
                provisional,
                #[cfg(test)]
                decoded_at,
            } if revision == requested_revision
                && revision > cache.base_revision
                && cache.needs_layout_since.is_none() =>
            {
                let mut patch = Patch {
                    revision,
                    dl,
                    fragments,
                    provisional,
                };
                if !cache.overlays.contains_key(&unit) && cache.overlays.len() >= MAX_OVERLAYS {
                    continue;
                }
                let (mut pages, _) = cache.snapshot();
                // Stage and publish the same row replacements. Replaying a just-accepted
                // patch here would decode it twice before GPUI gets a frame.
                let Some(staged) = patch.stage(&pages, &mut cache.fonts, true) else {
                    continue;
                };
                patch.provisional = staged.provisional;
                apply_replacements(&mut pages, staged.pages);
                cache.overlays.insert(unit, patch);
                Update::Frame(Frame {
                    revision,
                    pages: pages.into(),
                    timing: Timing::Paragraph {
                        total_us,
                        provisional: staged.provisional,
                        #[cfg(test)]
                        compose_us: decoded_at.elapsed().as_micros() as u64,
                    },
                })
            }
            LiveEvent::Status { revision, message } if revision == requested_revision => {
                Update::Status { revision, message }
            }
            LiveEvent::Located { id, result } => Update::Located { id, result },
            _ => continue,
        };
        if output.send(update).await.is_err() {
            break;
        }
        // Store after the frame is on its way so the disk write never delays it.
        if let Some(disk) = disk
            && let Some(store) = pending_store
        {
            disk.store_native(&store.key, &store.pages, &mut asset_memo);
        }
    }
    Ok(())
}

impl PreparedPage {
    fn needs_pdf(&self, revision: u64) -> bool {
        match self.drawing {
            Drawing::Native(_) => false,
            Drawing::Pdf {
                revision: raster_revision,
                ..
            } => raster_revision != revision,
            Drawing::Unavailable(_) => true,
        }
    }
}

impl Cache {
    fn invalidate(&mut self, revision: u64, touched: &[i64], structural: bool) {
        if structural {
            self.needs_layout_since = Some(revision);
            self.overlays.clear();
        } else {
            for id in touched {
                self.overlays.remove(id);
            }
        }
    }

    async fn layout(
        &mut self,
        revision: u64,
        page_count: usize,
        pages: Vec<LivePage>,
        pdf_data: Option<&[u8]>,
    ) -> Result<(), String> {
        if !(1..=MAX_PAGES).contains(&page_count) {
            return Err(format!(
                "This build supports 1–{MAX_PAGES} preview pages, not {page_count}."
            ));
        }
        if revision < self.base_revision {
            return Err("rtex delivered a page delta older than the current base layout.".into());
        }
        self.base.truncate(page_count);
        self.json.truncate(page_count);
        let mut changed = pages.into_iter().peekable();
        for number in 1..=page_count {
            if changed.peek().is_some_and(|page| page.number == number) {
                let (page, json) = prepare_page(
                    changed.next().expect("peeked changed page"),
                    pdf_data,
                    revision,
                    &mut self.fonts,
                    self.retain_json,
                )
                .await;
                if let Some(slot) = self.base.get_mut(number - 1) {
                    *slot = page;
                } else {
                    self.base.push(page);
                }
                if let Some(slot) = self.json.get_mut(number - 1) {
                    *slot = json;
                } else {
                    self.json.push(json);
                }
            } else if let Some(page) = self.base.get_mut(number - 1) {
                // Raw literals can change the PDF without changing an unsupported display list.
                if let Some(pdf_data) = pdf_data
                    && !matches!(page.drawing, Drawing::Native(_))
                {
                    page.drawing = fallback(pdf_data, number, page.size, revision).await;
                }
            } else {
                return Err(format!("The layout omitted preview page {number}."));
            }
        }
        if changed.next().is_some() {
            return Err("rtex returned duplicate or out-of-range pages.".into());
        }
        self.base_revision = revision;
        if self
            .needs_layout_since
            .is_some_and(|mutation| mutation <= revision)
        {
            self.needs_layout_since = None;
        }
        // A first-row anchor is not enough to rebase a provisional patch onto a new layout.
        self.overlays
            .retain(|_, patch| patch.revision > revision && !patch.provisional);
        Ok(())
    }

    async fn recover_unavailable_pages(&mut self, pdf_data: Result<Arc<[u8]>, String>) {
        for (index, page) in self.base.iter_mut().enumerate() {
            if page.needs_pdf(self.base_revision) {
                match &pdf_data {
                    Ok(data) => {
                        page.drawing =
                            fallback(data, index + 1, page.size, self.base_revision).await
                    }
                    Err(error) => match &mut page.drawing {
                        Drawing::Unavailable(reason) => {
                            reason.push(' ');
                            reason.push_str(error);
                        }
                        _ => page.drawing = Drawing::Unavailable(error.clone()),
                    },
                }
            }
        }
    }

    fn snapshot(&mut self) -> (Vec<PreparedPage>, Option<u64>) {
        let mut pages = self.base.clone();
        let mut revision = None;
        self.overlays.retain(|_, patch| {
            let Some(staged) = patch.stage(&pages, &mut self.fonts, patch.provisional) else {
                return false;
            };
            revision =
                Some(revision.map_or(patch.revision, |current: u64| current.max(patch.revision)));
            apply_replacements(&mut pages, staged.pages);
            true
        });
        (pages, revision)
    }

    /// The retained display lists of a fully native base layout, ready to persist.
    fn native_pages(&self) -> Option<Vec<CachedPage>> {
        if self.json.len() != self.base.len()
            || self
                .base
                .iter()
                .any(|page| !matches!(page.drawing, Drawing::Native(_)))
        {
            return None;
        }
        self.base
            .iter()
            .zip(&self.json)
            .map(|(page, json)| {
                Some(CachedPage {
                    size: page.size,
                    dl: json.clone()?,
                })
            })
            .collect()
    }
}

fn apply_replacements(pages: &mut [PreparedPage], staged: Vec<(usize, Page)>) {
    for (index, page) in staged {
        pages[index].drawing = Drawing::Native(Arc::new(page));
    }
}

impl Patch {
    fn stage(
        &self,
        pages: &[PreparedPage],
        fonts: &mut FontCache,
        allow_provisional: bool,
    ) -> Option<StagedPatch> {
        let mut from_page = BTreeMap::<usize, Vec<RowPlacement>>::new();
        for fragment in &self.fragments {
            let index = fragment.page.checked_sub(1)?;
            if fragment.xs.is_empty() || fragment.xs.len() != fragment.baselines.len() {
                return None;
            }
            let rows = from_page.entry(index).or_default();
            for (row, (&x, &baseline)) in fragment.xs.iter().zip(&fragment.baselines).enumerate() {
                rows.push(RowPlacement {
                    row: fragment.first_line.checked_add(i32::try_from(row).ok()?)?,
                    x,
                    baseline,
                });
            }
        }
        if !self.provisional
            && let Some(pages) = self.stage_exact(pages, &from_page, fonts)
        {
            return Some(StagedPatch {
                pages,
                provisional: false,
            });
        }
        // A provisional patch may reflow one existing paragraph on one native page.
        // Never guess where a new, split, or unanchored unit belongs.
        if !allow_provisional || self.fragments.len() != 1 {
            return None;
        }
        let (index, rows) = from_page.pop_first()?;
        let Drawing::Native(page) = &pages.get(index)?.drawing else {
            return None;
        };
        let unit = page.anchored_unit(rows.get(..1)?)?;
        if pages.iter().enumerate().any(|(i, p)| {
            index != i && matches!(&p.drawing, Drawing::Native(p) if p.contains_unit(unit))
        }) {
            return None;
        }
        let page = page
            .replace_provisional_unit(unit, &self.dl, &rows, fonts)
            .ok()?;
        Some(StagedPatch {
            pages: vec![(index, page)],
            provisional: true,
        })
    }

    fn stage_exact(
        &self,
        pages: &[PreparedPage],
        from_page: &BTreeMap<usize, Vec<RowPlacement>>,
        fonts: &mut FontCache,
    ) -> Option<Vec<(usize, Page)>> {
        let mut unit = None;
        for (&index, rows) in from_page {
            let Drawing::Native(page) = &pages.get(index)?.drawing else {
                return None;
            };
            // Paragraph IDs belong to the session; page-line unit IDs belong to the capture.
            // Bind the two using unique (row, x, baseline) anchors on the authoritative pages.
            let anchored = page.anchored_unit(rows)?;
            if unit
                .replace(anchored)
                .is_some_and(|previous| previous != anchored)
            {
                return None;
            }
        }
        let unit = unit?;
        let mut staged = Vec::new();
        for (index, page) in pages.iter().enumerate() {
            if let Drawing::Native(page) = &page.drawing
                && page.contains_unit(unit)
            {
                let rows = from_page.get(&index)?;
                staged.push((
                    index,
                    page.replace_unit_cached(unit, &self.dl, rows, fonts).ok()?,
                ));
            }
        }
        (staged.len() == from_page.len() && !staged.is_empty()).then_some(staged)
    }
}

async fn prepare_page(
    page: LivePage,
    pdf_data: Option<&[u8]>,
    revision: u64,
    fonts: &mut FontCache,
    retain_json: bool,
) -> (PreparedPage, Option<Arc<[u8]>>) {
    let size = dimensions(&page.dl);
    // Retain the serialized display list for the persistent native cache before
    // decoding consumes it; only natively decoded pages are ever persisted.
    let json = if retain_json && page.exact {
        serde_json::to_vec(&page.dl).ok().map(Arc::from)
    } else {
        None
    };
    let native = if page.exact {
        Page::decode_cached(page.dl, fonts)
    } else {
        Err("rtex marked this page as degraded.".into())
    };
    let drawing = match native {
        Ok(page) => Drawing::Native(Arc::new(page)),
        Err(error) => {
            #[cfg(test)]
            if std::env::var_os("LUSTRINE_AMAS_ZIP").is_some() {
                eprintln!("Native page {} rejected: {error}", page.number);
            }
            match pdf_data {
                Some(pdf_data) => fallback(pdf_data, page.number, size, revision).await,
                None => Drawing::Unavailable(error),
            }
        }
    };
    let json = if matches!(drawing, Drawing::Native(_)) {
        json
    } else {
        None
    };
    (PreparedPage { size, drawing }, json)
}

fn dimensions(dl: &Value) -> (f32, f32) {
    let px = |key| {
        dl[key]
            .as_i64()
            .filter(|size| *size > 0)
            .map(|size| (size as f64 * 96.0 / (72.27 * 65_536.0)) as f32)
    };
    (
        px("page_width").unwrap_or(432.),
        px("page_height").unwrap_or(480.),
    )
}

async fn fallback(pdf_data: &[u8], page: usize, size: (f32, f32), revision: u64) -> Drawing {
    match pdf::rasterize(pdf_data, page, size).await {
        Ok(image) => Drawing::Pdf { image, revision },
        Err(error) => Drawing::Unavailable(error),
    }
}

#[cfg(test)]
mod perf_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    async fn frame(rx: &mut mpsc::Receiver<Update>, matches: impl Fn(&Frame) -> bool) -> Frame {
        tokio::time::timeout(Duration::from_secs(50), async {
            while let Some(update) = rx.recv().await {
                match update {
                    Update::Frame(frame) if matches(&frame) => return frame,
                    Update::Status { message, .. } => eprintln!("{message}"),
                    _ => {}
                }
            }
            panic!("the preview session closed before the target frame");
        })
        .await
        .expect("timed out waiting for the target frame")
    }

    #[tokio::test]
    #[ignore = "requires a trusted local AMAS ZIP (LUSTRINE_AMAS_ZIP), rtex, TeX Live/Biber, and Ghostscript"]
    async fn real_amas_import_previews_and_exports_after_lus_round_trip() {
        use crate::{document::BlockKind, export, latex_project, storage};

        let path = std::env::var_os("LUSTRINE_AMAS_ZIP")
            .expect("set LUSTRINE_AMAS_ZIP to the trusted sample archive");
        let doc = latex_project::import(std::path::Path::new(&path)).unwrap();
        assert_eq!(
            doc.blocks
                .iter()
                .filter(|block| block.kind == BlockKind::Heading)
                .map(|block| block.text.as_str())
                .collect::<Vec<_>>(),
            [
                "Introduction",
                "Related Work",
                "System Architecture and Design",
                "Experimental Setup",
                "Results and Analysis",
                "Discussion",
                "Conclusion",
                "AI statement",
            ]
        );
        assert!(
            doc.blocks
                .iter()
                .any(|block| block.kind == BlockKind::Subsubheading && block.text == "Pathfinding")
        );
        let dest = tempfile::tempdir().unwrap();
        let project = dest.path().join("AMAS.lus");
        storage::save_checked(&project, &doc, None).unwrap();
        let doc = storage::load_project(&project).unwrap();
        let text = doc.generate().source;
        let (source, input) = watch::channel(Source {
            revision: 1,
            text: text.clone(),
        });
        let (output, mut rx) = mpsc::channel(8);
        let bundle = doc.latex_project.clone();
        let worker =
            tokio::spawn(
                async move { run_project(input, output, None, bundle.as_deref(), None).await },
            );
        let mut diagnostics = Vec::new();
        let laid_out = tokio::time::timeout(Duration::from_secs(120), async {
            while let Some(update) = rx.recv().await {
                match update {
                    Update::Frame(frame) => {
                        if let Timing::Layout { converged, wall_ms } = frame.timing {
                            eprintln!(
                                "AMAS layout: {} pages, {wall_ms} ms, converged={converged}",
                                frame.pages.len()
                            );
                            if converged {
                                return frame;
                            }
                        }
                    }
                    Update::Status { message, .. } => diagnostics.push(message),
                    _ => (),
                }
            }
            panic!("the AMAS preview stopped before a converged layout: {diagnostics:?}");
        })
        .await
        .expect("AMAS preview did not converge within 120 seconds");
        assert_eq!(laid_out.pages.len(), 27);
        for (index, page) in laid_out.pages.iter().enumerate() {
            assert!(
                matches!(page.drawing, Drawing::Native(_)),
                "AMAS page {} must render natively",
                index + 1
            );
        }
        let Drawing::Native(cover) = &laid_out.pages[0].drawing else {
            unreachable!()
        };
        assert_eq!(cover.images().len(), 1, "cover EPS logo was not painted");
        assert!(laid_out.pages.iter().any(
            |page| matches!(&page.drawing, Drawing::Native(native) if native.has_blue_glyphs())
        ));
        // The layout is published before its diagnostics; wait for its remaining box notices.
        let Some(Update::Status { message, .. }) =
            tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
        else {
            panic!("AMAS did not report final layout notices");
        };
        diagnostics.push(message);
        for message in diagnostics
            .iter()
            .filter(|message| message.as_str() != "Starting rtex…")
        {
            eprintln!("AMAS diagnostics: {message}");
            assert!(
                message.lines().all(|line| line.contains(r"Underfull \hbox")
                    || (line.contains("destination") && line.contains("duplicate"))),
                "Unexpected AMAS diagnostic: {message}"
            );
        }
        eprintln!("AMAS preview: {} native pages", laid_out.pages.len());
        drop(source);
        worker.await.unwrap().unwrap();

        let pdf = dest.path().join("AMAS.pdf");
        tokio::task::spawn_blocking(move || {
            let log =
                export::pdf_with_log(&text, doc.latex_project.as_deref().unwrap(), &pdf).unwrap();
            assert!(log.contains("(27 pages,"));
            for line in log.lines() {
                let folded = line.trim_start().to_ascii_lowercase();
                let mut words = folded.split_whitespace();
                let warning = match words.next() {
                    Some("warning" | "warning:") => true,
                    Some("latex") => words.next().is_some_and(|word| word.starts_with("warning")),
                    Some("package" | "class") => {
                        words.nth(1).is_some_and(|word| word.starts_with("warning"))
                    }
                    _ => false,
                };
                if warning
                    || folded.starts_with('!')
                    || folded.starts_with("overfull")
                    || folded.starts_with("underfull")
                {
                    assert!(
                        folded.starts_with("underfull \\hbox")
                            || (folded.contains("duplicate") && folded.contains("destination")),
                        "Unexpected AMAS export diagnostic: {line}"
                    );
                }
            }
            let bytes = std::fs::read(&pdf).unwrap();
            assert!(bytes.starts_with(b"%PDF-"));
            eprintln!("AMAS PDF export: {} bytes", bytes.len());
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires rtex 0.0.9 and TeX Live with amsmath, hyperref, and Computer Modern"]
    async fn real_pipeline_previews_imported_math_and_colored_links_natively() {
        let input = tempfile::tempdir().unwrap();
        std::fs::write(
            input.path().join("main.tex"),
            r"\documentclass{article}
\usepackage{amsmath}
\usepackage[colorlinks=true,urlcolor=blue]{hyperref}
\begin{document}
\section{Method}
\href{https://example.org}{Blue link}. Inline math $x_j \le \Delta$.
\[ \left(\frac{\sum_{k=1}^n x_k}{\sqrt{n}} \right) \]
\end{document}",
        )
        .unwrap();
        let doc = crate::latex_project::import(input.path()).unwrap();
        let (source, input) = watch::channel(Source {
            revision: 1,
            text: doc.generate().source,
        });
        let (out, mut rx) = mpsc::channel(8);
        let worker = tokio::spawn(async move {
            run_project(input, out, None, doc.latex_project.as_deref(), None).await
        });
        let rendered = frame(&mut rx, |update| {
            matches!(
                update.timing,
                Timing::Layout {
                    converged: true,
                    ..
                }
            )
        })
        .await;
        let Drawing::Native(page) = &rendered.pages[0].drawing else {
            panic!("legacy math or colored link caused PDF fallback");
        };
        assert!(
            page.has_blue_glyphs(),
            "the link's blue glyphs were not painted"
        );
        drop(source);
        worker.await.unwrap().unwrap();
    }

    #[tokio::test]
    #[ignore = "requires rtex 0.0.9 and TeX Live"]
    async fn real_pipeline_previews_imported_entry_and_companion_file() {
        let input_dir = tempfile::tempdir().unwrap();
        let root = input_dir.path();
        let text = r"\documentclass{article}
\begin{document}
\input{parts/text}
\end{document}";
        std::fs::create_dir(root.join("parts")).unwrap();
        std::fs::write(root.join("parts/text.tex"), "Text from a companion file.").unwrap();
        std::fs::write(root.join("paper.tex"), text).unwrap();
        let doc = crate::latex_project::import(root).unwrap();
        drop(input_dir);
        let (source, input) = watch::channel(Source {
            revision: 1,
            text: doc.generate().source,
        });
        let (output, mut rx) = mpsc::channel(8);
        let worker = tokio::spawn(async move {
            run_project(input, output, None, doc.latex_project.as_deref(), None).await
        });
        let laid_out = |update: &Frame| {
            matches!(
                update.timing,
                Timing::Layout {
                    converged: true,
                    ..
                }
            )
        };
        let before = frame(&mut rx, laid_out).await;
        assert_eq!(before.pages.len(), 1);
        assert!(matches!(before.pages[0].drawing, Drawing::Native(_)));
        source.send_replace(Source {
            revision: 2,
            text: text.replace(r"\end{document}", r"\newpage A new page.\end{document}"),
        });
        let after = frame(&mut rx, |update| update.revision == 2 && laid_out(update)).await;
        assert_eq!(after.pages.len(), 2);
        drop(source);
        worker.await.unwrap().unwrap();
    }

    #[tokio::test]
    #[ignore = "requires rtex 0.0.9 and TeX Live with the new-project default packages and Biber"]
    async fn real_pipeline_resolves_native_bibliography() {
        use crate::{
            document::{BlockKind, Document},
            latex_project::MANAGED_BIBTEX,
        };

        let mut document = Document::new();
        document.blocks[0].kind = BlockKind::RawLatex;
        document.blocks[0].text = r"A citation \cite{fixture}.".into();
        // An unresolved citation can still typeset, but only a printed entry adds page two.
        document.preamble = r"\AtEveryBibitem{\global\let\FixturePrinted\relax}
\AtEndDocument{\ifdefined\FixturePrinted\newpage Bibliography printed.\fi}"
            .into();
        document.latex_project = Some(
            Bundle::with_bibtex(
                None,
                MANAGED_BIBTEX.into(),
                "@book{fixture,author={Ada Author},title={Local Reference},year={2026}}".into(),
            )
            .unwrap(),
        );
        let (source, input) = watch::channel(Source {
            revision: 1,
            text: document.generate().source,
        });
        let (output, mut rx) = mpsc::channel(8);
        let worker = tokio::spawn(async move {
            run_project(input, output, None, document.latex_project.as_deref(), None).await
        });
        let rendered = frame(&mut rx, |update| {
            update.revision == 1
                && matches!(
                    update.timing,
                    Timing::Layout {
                        converged: true,
                        ..
                    }
                )
        })
        .await;
        assert_eq!(rendered.pages.len(), 2, "the cited entry was not printed");
        assert!(
            rendered
                .pages
                .iter()
                .all(|page| matches!(page.drawing, Drawing::Native(_))),
            "both pages must render natively"
        );
        drop(source);
        worker.await.unwrap().unwrap();
    }

    #[tokio::test]
    #[ignore = "requires rtex 0.0.9 and TeX Live with the new-project default packages and xcolor"]
    async fn real_pipeline_applies_managed_package_preamble_changes() {
        use crate::document::{BlockKind, Document};

        let mut document = Document::new();
        document.blocks[0].kind = BlockKind::RawLatex;
        document.blocks[0].text =
            r"\ifcsname color@RoyalBlue\endcsname Managed package enabled.\else Default layout.\fi"
                .into();
        let (source, input) = watch::channel(Source {
            revision: 1,
            text: document.generate().source,
        });
        let (output, mut rx) = mpsc::channel(8);
        let worker = tokio::spawn(run(input, output));
        let laid_out = |frame: &Frame| {
            matches!(
                frame.timing,
                Timing::Layout {
                    converged: true,
                    ..
                }
            )
        };
        let before = frame(&mut rx, laid_out).await;
        document.packages.insert(
            "xcolor".into(),
            [("dvipsnames".into(), "true".into())].into(),
        );
        source.send_replace(Source {
            revision: 2,
            text: document.generate().source,
        });
        let after = frame(&mut rx, |frame| frame.revision == 2 && laid_out(frame)).await;
        let (Drawing::Native(original), Drawing::Native(updated)) =
            (&before.pages[0].drawing, &after.pages[0].drawing)
        else {
            panic!("expected a native frame before and after the edit");
        };
        assert!(!Arc::ptr_eq(original, updated));
        drop(source);
        worker.await.unwrap().unwrap();
    }

    #[tokio::test]
    #[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
    async fn real_pipeline_replaces_a_live_row_and_reuses_the_other_page() {
        let sample = include_str!("../fixtures/realtime.tex");
        let (source, input) = watch::channel(Source {
            revision: 1,
            text: sample.into(),
        });
        let (output, mut rx) = mpsc::channel(8);
        let worker = tokio::spawn(run(input, output));
        let initial = frame(&mut rx, |frame| {
            matches!(
                frame.timing,
                Timing::Layout {
                    converged: true,
                    ..
                }
            )
        })
        .await;
        assert_eq!(initial.pages.len(), 2);
        source.send_replace(Source {
            revision: 2,
            text: sample.replacen("careful", "precise", 1),
        });
        let live = frame(&mut rx, |frame| {
            frame.revision == 2 && matches!(frame.timing, Timing::Paragraph { .. })
        })
        .await;
        let Drawing::Native(first) = &initial.pages[0].drawing else {
            panic!("expected a native first page")
        };
        let Drawing::Native(edited) = &live.pages[0].drawing else {
            panic!("expected a native edit")
        };
        assert!(!Arc::ptr_eq(first, edited));
        let Drawing::Native(second) = &initial.pages[1].drawing else {
            panic!("expected a native second page")
        };
        let Drawing::Native(unchanged) = &live.pages[1].drawing else {
            panic!("expected a native second page")
        };
        assert!(Arc::ptr_eq(second, unchanged));
        let _ = frame(&mut rx, |frame| {
            frame.revision == 2
                && matches!(
                    frame.timing,
                    Timing::Layout {
                        converged: true,
                        ..
                    }
                )
        })
        .await;
        drop(source);
        worker.await.unwrap().unwrap();
    }

    #[tokio::test]
    #[ignore = "requires rtex 0.0.9 and TeX Live with the new-project default packages"]
    async fn real_pipeline_previews_taller_and_wrapped_text_before_full_layout() {
        use crate::document::{BlockKind, Document};

        let mut document = Document::new();
        let body =
            "Here is a plain paragraph with enough ordinary words to fill most of the first line.";
        let following = "\n\nThis paragraph should follow the first one.";
        document.blocks[0].kind = BlockKind::RawLatex;
        document.blocks[0].text = format!("{body}{following}");
        let (source, input) = watch::channel(Source {
            revision: 1,
            text: document.generate().source,
        });
        let (output, mut rx) = mpsc::channel(8);
        let worker = tokio::spawn(run(input, output));
        let converged = |f: &Frame| {
            matches!(
                f.timing,
                Timing::Layout {
                    converged: true,
                    ..
                }
            )
        };
        let initial = frame(&mut rx, converged).await;
        assert_eq!(initial.pages.len(), 1);
        assert!(matches!(initial.pages[0].drawing, Drawing::Native(_)));

        let typing = " A few more letters now make it wrap onto the next line.";
        let mut before = initial;
        let mut latency = Vec::new();
        for (index, suffix) in (2..=typing.len())
            .map(|len| &typing[..len])
            .chain(std::iter::once(" A"))
            .enumerate()
        {
            let revision = index as u64 + 2;
            document.blocks[0].text = format!("{body}{suffix}{following}");
            let started = tokio::time::Instant::now();
            source.send_replace(Source {
                revision,
                text: document.generate().source,
            });
            let live = frame(&mut rx, |f| f.revision == revision).await;
            latency.push(started.elapsed().as_secs_f64() * 1000.);
            assert!(
                matches!(
                    live.timing,
                    Timing::Paragraph {
                        provisional: true,
                        ..
                    }
                ),
                "expected revision {revision} to appear provisionally before the full layout"
            );
            let (Drawing::Native(old), Drawing::Native(new)) =
                (&before.pages[0].drawing, &live.pages[0].drawing)
            else {
                panic!("expected a native frame before and after the edit");
            };
            assert!(!Arc::ptr_eq(old, new));
            before = live;
            tokio::time::sleep_until(started + Duration::from_millis(75)).await;
        }
        latency.sort_by(f64::total_cmp);
        eprintln!(
            "{} provisional edits: submission to prepared frame median {:.2} ms, p95 {:.2} ms",
            latency.len(),
            latency[latency.len() / 2],
            latency[(latency.len() * 95).div_ceil(100) - 1],
        );
        let final_frame = frame(&mut rx, |f| f.revision == before.revision && converged(f)).await;
        let (Drawing::Native(live), Drawing::Native(final_page)) =
            (&before.pages[0].drawing, &final_frame.pages[0].drawing)
        else {
            panic!("expected a native provisional and final frame");
        };
        assert!(!Arc::ptr_eq(live, final_page));
        drop(source);
        worker.await.unwrap().unwrap();
    }

    #[tokio::test]
    #[ignore = "requires rtex 0.0.9, provisioned TeX Live, and Ghostscript"]
    async fn real_pipeline_falls_back_when_colour_conventions_are_ambiguous() {
        let sample = include_str!("../fixtures/first-typesetting.tex");
        let text = sample
            .replacen(
                r"\usepackage{fontspec}",
                r"\usepackage{xcolor}\usepackage{fontspec}",
                1,
            )
            .replacen(
                r"\begin{document}",
                r#"\begin{document}\directlua{pdf.setpageattributes("/Rotate 000")}"#,
                1,
            )
            .replacen("A short page", r"\textcolor{red}{A short page}", 1);
        let (source, input) = watch::channel(Source {
            revision: 1,
            text: text.clone(),
        });
        let (output, mut rx) = mpsc::channel(8);
        let worker = tokio::spawn(run(input, output));
        let rendered = frame(&mut rx, |frame| {
            frame
                .pages
                .iter()
                .any(|page| matches!(page.drawing, Drawing::Pdf { .. }))
        })
        .await;
        let Drawing::Pdf { image: page, .. } = &rendered.pages[0].drawing else {
            unreachable!()
        };
        assert!(
            page.as_bytes(0)
                .unwrap()
                .as_chunks::<4>()
                .0
                .contains(&[0, 0, 255, 255])
        );
        source.send_replace(Source {
            revision: 2,
            text: text.replacen("Rotate 000", "Rotate 180", 1),
        });
        let updated = frame(&mut rx, |frame| {
            frame.revision == 2
                && frame
                    .pages
                    .iter()
                    .any(|page| matches!(page.drawing, Drawing::Pdf { revision: 2, .. }))
        })
        .await;
        let Drawing::Pdf { image: rotated, .. } = &updated.pages[0].drawing else {
            unreachable!()
        };
        assert_ne!(page.as_bytes(0), rotated.as_bytes(0));
        drop(source);
        worker.await.unwrap().unwrap();
    }

    #[tokio::test]
    #[ignore = "reproduction: requires LUSTRINE_REPRO_LUS pointing at a saved .lus project"]
    async fn repro_app_flow_cache_round_trip() {
        let path = std::env::var_os("LUSTRINE_REPRO_LUS").expect("set LUSTRINE_REPRO_LUS");
        let doc = crate::storage::load_project(std::path::Path::new(&path)).unwrap();
        let text = doc.generate().source.clone();
        let bundle = doc.latex_project.clone();
        let digest = bundle
            .as_deref()
            .map_or(0, crate::latex_project::Bundle::cache_digest);
        // A fresh load must generate the byte-identical source, or reopen keys miss.
        let doc2 = crate::storage::load_project(std::path::Path::new(&path)).unwrap();
        let text2 = doc2.generate().source.clone();
        let digest2 = doc2
            .latex_project
            .as_deref()
            .map_or(0, crate::latex_project::Bundle::cache_digest);
        eprintln!(
            "source: {} bytes, reload identical: {} (digest {digest:#x} vs {digest2:#x})",
            text.len(),
            text == text2
        );
        assert_eq!(text, text2, "reloaded document generates different source");
        assert_eq!(digest, digest2);

        let temp = tempfile::tempdir().unwrap();
        let disk = DiskCache::new(temp.path().join("preview-cache"));
        let key = DiskCache::key(&text, digest);

        // Phase 1: compile, then close as soon as the first layout renders —
        // the app flow of a user who closes before convergence.
        let (source, input) = watch::channel(Source {
            revision: 0,
            text: text.clone(),
        });
        let (output, mut rx) = mpsc::channel(8);
        let worker_disk = disk.clone();
        let worker_bundle = bundle.clone();
        let worker = tokio::spawn(async move {
            run_project(
                input,
                output,
                None,
                worker_bundle.as_deref(),
                Some(&worker_disk),
            )
            .await
        });
        let started = tokio::time::Instant::now();
        tokio::time::timeout(Duration::from_secs(240), async {
            while let Some(update) = rx.recv().await {
                match update {
                    Update::Frame(frame) => {
                        if let Timing::Layout { converged, wall_ms } = frame.timing {
                            eprintln!(
                                "layout at {:?}: converged={converged} wall_ms={wall_ms} pages={}",
                                started.elapsed(),
                                frame.pages.len()
                            );
                        }
                        return frame;
                    }
                    Update::Status { message, .. } => eprintln!("status: {message}"),
                    _ => {}
                }
            }
            panic!("session closed before the first frame");
        })
        .await
        .expect("timed out waiting for the first layout");
        eprintln!("closing after the first layout at {:?}", started.elapsed());
        drop(source);
        worker.await.unwrap().unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let stored = loop {
            if let Some(cached) = disk.load(&key) {
                break Some(cached);
            }
            if tokio::time::Instant::now() > deadline {
                break None;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        match &stored {
            Some(cached) => eprintln!(
                "STORED: {} pages, {} dl bytes",
                cached.pages.len(),
                cached.pages.iter().map(|page| page.dl.len()).sum::<usize>()
            ),
            None => eprintln!("NOT STORED"),
        }
        assert!(
            stored.is_some(),
            "closing after the first rendered layout must still persist the preview"
        );

        // Phase 2: reopen — cached native frames must arrive before live frames.
        let (source, input) = watch::channel(Source {
            revision: 0,
            text: text.clone(),
        });
        let (output, mut rx) = mpsc::channel(8);
        let worker_disk = disk.clone();
        let worker_bundle = bundle.clone();
        let worker = tokio::spawn(async move {
            run_project(
                input,
                output,
                None,
                worker_bundle.as_deref(),
                Some(&worker_disk),
            )
            .await
        });
        let mut live_seen = false;
        let cached = tokio::time::timeout(Duration::from_secs(60), async {
            while let Some(update) = rx.recv().await {
                match update {
                    Update::CachedFrame(frame) => return frame,
                    Update::Frame(_) => live_seen = true,
                    _ => {}
                }
            }
            panic!("session closed before the cached frame");
        })
        .await
        .expect("timed out waiting for the cached frame");
        assert!(!live_seen, "the live layout beat the cached preview");
        assert!(
            cached
                .pages
                .iter()
                .all(|page| matches!(page.drawing, Drawing::Native(_))),
            "cached pages must re-decode as native pages"
        );
        eprintln!("reopen served {} cached native pages", cached.pages.len());
        // Stop draining so the publisher's remaining sends fail instead of blocking.
        drop(rx);
        drop(source);
        worker.await.unwrap().unwrap();
    }

    #[tokio::test]
    #[ignore = "requires rtex 0.0.9 and TeX Live"]
    async fn real_pipeline_reopen_serves_the_cached_native_preview() {
        let sample = include_str!("../fixtures/realtime.tex");
        let temp = tempfile::tempdir().unwrap();
        let disk = DiskCache::new(temp.path().join("preview-cache"));
        let key = DiskCache::key(sample, 0);

        // First session: close as soon as the first layout renders, like a user
        // who closes before convergence — the preview must still be persisted.
        let (source, input) = watch::channel(Source {
            revision: 1,
            text: sample.into(),
        });
        let (output, mut rx) = mpsc::channel(8);
        let worker_disk = disk.clone();
        let worker = tokio::spawn(async move {
            run_project(input, output, None, None, Some(&worker_disk)).await
        });
        let first = frame(&mut rx, |frame| {
            matches!(frame.timing, Timing::Layout { .. })
        })
        .await;
        drop(source);
        worker.await.unwrap().unwrap();

        // The store follows the frame send; poll briefly for the entry.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let cached = loop {
            if let Some(cached) = disk.load(&key) {
                break cached;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the first rendered layout was not persisted"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(cached.pages.len(), first.pages.len());
        let entry_bytes: usize = cached.pages.iter().map(|page| page.dl.len()).sum();
        eprintln!(
            "cached native entry: {} pages, {entry_bytes} display-list bytes",
            cached.pages.len()
        );

        // Second session: the cached native frames arrive before any live frame.
        let (source, input) = watch::channel(Source {
            revision: 1,
            text: sample.into(),
        });
        let (output, mut rx) = mpsc::channel(8);
        let worker_disk = disk.clone();
        let worker = tokio::spawn(async move {
            run_project(input, output, None, None, Some(&worker_disk)).await
        });
        let mut live_seen = false;
        let mut first_pages = 0;
        let cached = tokio::time::timeout(Duration::from_secs(50), async {
            while let Some(update) = rx.recv().await {
                match update {
                    Update::CachedFrame(frame) => {
                        if first_pages == 0 {
                            first_pages = frame.pages.len();
                        }
                        if frame.pages.len() == first.pages.len() {
                            return frame;
                        }
                    }
                    Update::Frame(_) => live_seen = true,
                    _ => {}
                }
            }
            panic!("the preview session closed before the full cached frame");
        })
        .await
        .expect("timed out waiting for the cached frame");
        assert!(!live_seen, "the live layout beat the cached preview");
        assert_eq!(first_pages, 1, "page one should publish before the rest");
        assert_eq!(cached.revision, 1);
        assert!(
            cached
                .pages
                .iter()
                .all(|page| matches!(page.drawing, Drawing::Native(_))),
            "cached pages must re-decode as native pages"
        );
        drop(source);
        worker.await.unwrap().unwrap();
    }
}
