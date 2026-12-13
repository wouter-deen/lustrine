use std::{cell::RefCell, collections::BTreeMap, io::Cursor, path::Path, sync::Arc};

use gpui_kit::{
    AppContext as _, Context, Entity, EntityId, ExternalPaths, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, RenderImage,
    StatefulInteractiveElement as _, Styled as _, Window,
    component::{
        Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        label::Label,
        scroll::ScrollableElement as _,
    },
    div, img, px,
};
use image::{Frame, ImageFormat, ImageReader, Limits};

use super::{Workspace, latex_symbols::asset_paths, writing_ui::SourceDrop};
use crate::{
    document::Document,
    latex_project::{Bundle, read_asset},
};

#[derive(Clone)]
pub(super) struct AssetDrag {
    project: EntityId,
    pub(super) path: String,
}

struct AssetDragPreview(String);

impl Render for AssetDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Label::new(self.0.clone())
    }
}

pub(super) fn asset_insertion(path: &str) -> Result<String, String> {
    if path
        .chars()
        .any(|ch| matches!(ch, '\\' | '{' | '}' | '%' | '#' | '$' | '~' | '&' | '^'))
    {
        return Err("This path contains TeX special characters. Rename the asset before dropping it into source.".into());
    }
    let extension = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    Ok(match extension.as_str() {
        "png" | "jpg" | "jpeg" | "pdf" | "eps" => format!(r"\includegraphics{{{path}}}"),
        "tex" => format!(r"\input{{{path}}}"),
        _ => path.to_owned(),
    })
}

pub(super) struct Assets {
    destination: Entity<InputState>,
    selected: Option<String>,
    preview: Option<(Arc<[u8]>, Preview)>,
    status: Option<String>,
    picking: bool,
    audit: RefCell<Option<(u64, Audit)>>,
}

impl Assets {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        Self {
            destination: cx.new(|cx| {
                InputState::new(window, cx).placeholder("Relative path, e.g. figures/plot.png")
            }),
            selected: None,
            preview: None,
            status: None,
            picking: false,
            audit: RefCell::new(None),
        }
    }
}

#[derive(Default)]
struct Audit {
    used: BTreeMap<String, Vec<String>>,
    missing: Vec<String>,
}

fn audit(document: &Document) -> Audit {
    let source = document.generate().source;
    let bundle = document.latex_project.as_deref();
    let main = bundle.map_or("main.tex", Bundle::main);
    let files: BTreeMap<_, _> = bundle.into_iter().flat_map(Bundle::assets).collect();
    let mut audit = Audit::default();
    let mut scan = |location: &str, source: &str| {
        let mut lines = source.match_indices('\n').map(|(i, _)| i).peekable();
        let mut line = 1;
        asset_paths(source, |command, literal, offset| {
            while lines.next_if(|i| *i < offset).is_some() {
                line += 1;
            }
            let path = literal.trim_start_matches("./");
            let extensions: &[&str] = match command {
                "input" | "include" => &[".tex"],
                "includegraphics" => &[
                    ".pdf", ".png", ".jpg", ".jpeg", ".eps", ".PDF", ".PNG", ".JPG", ".JPEG",
                    ".EPS",
                ],
                "includepdf" => &[".pdf"],
                "includesvg" => &[".svg"],
                "bibliography" => &[".bib"],
                _ => &[],
            };
            let candidates = std::iter::once(path.to_owned()).chain(
                extensions
                    .iter()
                    .filter(|_| Path::new(path).extension().is_none())
                    .map(|ext| format!("{path}{ext}")),
            );
            let at = format!("{location}:{line} (\\{command})");
            for candidate in candidates {
                if files.contains_key(candidate.as_str()) {
                    let uses = audit.used.entry(candidate).or_default();
                    if uses.len() < 100 {
                        uses.push(at);
                    }
                    return;
                }
                if candidate == main
                    || bundle.is_some_and(|bundle| bundle.bibtex_file(&candidate).is_some())
                {
                    return;
                }
            }
            if audit.missing.len() < 100 {
                audit.missing.push(format!("{literal} — {at}"));
            }
        });
    };
    scan(main, &source);
    for (path, bytes) in &files {
        if ["tex", "sty", "cls", "ltx", "tikz"].iter().any(|ext| {
            Path::new(path)
                .extension()
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(ext))
        }) && let Ok(text) = std::str::from_utf8(bytes)
        {
            scan(path, text);
        }
    }
    audit
}

enum Preview {
    Image(Arc<RenderImage>),
    Text(String),
}

fn preview(bytes: &[u8]) -> Preview {
    if let Ok(
        format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP),
    ) = image::guess_format(bytes)
    {
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(80 * 1024 * 1024);
        reader.limits(limits);
        return match reader.decode() {
            Ok(image) => {
                let mut pixels = image.thumbnail(640, 480).to_rgba8();
                for pixel in pixels.pixels_mut() {
                    pixel.0.swap(0, 2);
                }
                Preview::Image(Arc::new(RenderImage::new([Frame::new(pixels)])))
            }
            Err(_) => Preview::Text(
                "Image preview unavailable (invalid, unsupported, or too large).".into(),
            ),
        };
    }
    let prefix = &bytes[..bytes.len().min(4096)];
    let text = match std::str::from_utf8(prefix) {
        Ok(text) => Some(text),
        Err(error) if prefix.len() < bytes.len() && error.error_len().is_none() => {
            std::str::from_utf8(&prefix[..error.valid_up_to()]).ok()
        }
        Err(_) => None,
    };
    if let Some(text) = text
        && !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        let mut lines = text.lines();
        let mut excerpt = lines.by_ref().take(24).collect::<Vec<_>>().join("\n");
        if text.len() < bytes.len() || lines.next().is_some() {
            excerpt.push_str("\n…");
        }
        return Preview::Text(excerpt);
    }
    Preview::Text("No in-app preview for this file format.".into())
}

impl Workspace {
    pub(super) fn has_asset_drag(&self, drag: &AssetDrag) -> bool {
        self.assets.destination.entity_id() == drag.project
            && self
                .history
                .document()
                .latex_project
                .as_ref()
                .is_some_and(|bundle| bundle.asset(&drag.path).is_some())
    }

    pub(super) fn drop_asset_files(
        &mut self,
        paths: &ExternalPaths,
        target: Option<SourceDrop>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.assets.picking || self.projects.edits_blocked() || paths.paths().is_empty() {
            return;
        }
        if paths.paths().len() > 32 {
            self.projects.notice = Some("Drop up to 32 files at a time.".into());
            cx.notify();
            return;
        }
        let paths = paths.paths().to_vec();
        let into_source = target.is_some();
        let generation = self.assets.destination.clone();
        let snapshot = self.history.document().latex_project.clone();
        let original = snapshot.clone();
        let executor = cx.background_executor().clone();
        self.assets.picking = true;
        self.assets.status = None;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = executor
                .spawn(async move {
                    let mut bundle = original;
                    let mut insertions = Vec::new();
                    let mut last = String::new();
                    for path in paths {
                        let (name, bytes) = read_asset(&path)?;
                        if into_source {
                            insertions.push(asset_insertion(&name)?);
                        }
                        bundle = Some(Bundle::update_asset(
                            bundle.as_deref(),
                            None,
                            name.clone(),
                            Some(bytes),
                        )?);
                        last = name;
                    }
                    Ok::<_, String>((bundle, last, insertions.join("\n")))
                })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                if this.assets.destination != generation {
                    return;
                }
                this.assets.picking = false;
                match result {
                    Ok((bundle, last, source))
                        if !this.projects.edits_blocked()
                            && Bundle::same_snapshot(
                                &snapshot,
                                &this.history.document().latex_project,
                            ) =>
                    {
                        let applied = match target {
                            Some(target) => {
                                this.insert_source_drop(target, &source, bundle, window, cx)
                            }
                            None => this.edit(|doc| doc.latex_project = bundle, cx),
                        };
                        if applied {
                            this.pause_for_asset_trust(cx);
                            this.assets.selected = Some(last);
                            this.assets.preview = None;
                        }
                    }
                    result => {
                        let message = result.err().unwrap_or_else(|| {
                            "The project files changed. Try dropping again.".into()
                        });
                        if into_source {
                            this.projects.notice = Some(message);
                        } else {
                            this.assets.status = Some(message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn pause_for_asset_trust(&mut self, cx: &mut Context<Self>) {
        if self.stop_worker() {
            self.message = Some("Preview paused after assets changed. Start live again only if you trust these files.".into());
        }
        self.session += 1;
        self.trust_pending = false;
        self.trusted = false;
        cx.notify();
    }

    fn apply_asset(
        &mut self,
        old: Option<&str>,
        dest: String,
        bytes: Option<Vec<u8>>,
        cx: &mut Context<Self>,
    ) {
        let result = Bundle::update_asset(
            self.history.document().latex_project.as_deref(),
            old,
            dest.clone(),
            bytes,
        );
        self.assets.status = match result {
            Ok(bundle) => {
                if self.edit(|doc| doc.latex_project = Some(bundle), cx) {
                    self.pause_for_asset_trust(cx);
                    self.assets.selected = Some(dest);
                    self.assets.preview = None;
                    Some("Bundled with the project. Save to persist changes.".into())
                } else {
                    None
                }
            }
            Err(error) => Some(error),
        };
        cx.notify();
    }

    fn pick_asset(&mut self, old: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.assets.picking || self.projects.edits_blocked() {
            return;
        }
        self.assets.picking = true;
        self.assets.status = None;
        let input = self.assets.destination.clone();
        let destination = input.read(cx).value().trim().to_string();
        let snapshot = self.history.document().latex_project.clone();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                if old.is_some() {
                    "Replace Asset"
                } else {
                    "Add Asset"
                }
                .into(),
            ),
        });
        let executor = cx.background_executor().clone();
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = async {
                let paths = picker
                    .await
                    .map_err(|_| "The file picker stopped responding.")?
                    .map_err(|error| error.to_string())?;
                match paths.and_then(|paths| paths.into_iter().next()) {
                    Some(path) => {
                        executor
                            .spawn(async move { read_asset(&path).map(Some) })
                            .await
                    }
                    None => Ok(None),
                }
            }
            .await;
            let _ = view.update_in(cx, |this, _, cx| {
                if this.assets.destination != input {
                    return;
                }
                this.assets.picking = false;
                match result {
                    Ok(Some((name, bytes)))
                        if !this.projects.edits_blocked()
                            && Bundle::same_snapshot(
                                &snapshot,
                                &this.history.document().latex_project,
                            ) =>
                    {
                        let dest = old.clone().unwrap_or({
                            if destination.is_empty() {
                                name
                            } else {
                                destination
                            }
                        });
                        this.apply_asset(old.as_deref(), dest, Some(bytes), cx);
                    }
                    Ok(Some(_)) => {
                        this.assets.status = Some("The project files changed. Try again.".into())
                    }
                    Ok(None) => (),
                    Err(error) => this.assets.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn preview_asset(&mut self, bytes: Arc<[u8]>, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.assets.selected.clone();
        let input = self.assets.destination.clone();
        let executor = cx.background_executor().clone();
        self.assets.status = Some("Loading preview…".into());
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let sample = bytes.clone();
            let decoded = executor.spawn(async move { preview(&sample) }).await;
            let _ = view.update_in(cx, |this, _, cx| {
                if this.assets.destination == input && this.assets.selected == selected {
                    this.assets.preview = Some((bytes, decoded));
                    this.assets.status = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn assets_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let document = self.history.document();
        let bundle = document.latex_project.as_deref();
        let selected = self
            .assets
            .selected
            .as_deref()
            .and_then(|path| Some((path, bundle?.asset(path)?)));
        let busy = self.projects.edits_blocked() || self.assets.picking;
        let mut cache = self.assets.audit.borrow_mut();
        if cache
            .as_ref()
            .is_none_or(|(revision, _)| *revision != self.source_revision)
        {
            *cache = Some((self.source_revision, audit(document)));
        }
        let (_, audit) = cache.as_ref().expect("audit is populated");
        let mut panel = div()
            .debug_selector(|| "assets-panel".into())
            .size_full()
            .overflow_y_scrollbar()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .child(Label::new("Assets"))
            .on_drop(cx.listener(|view, paths: &ExternalPaths, window, cx| {
                view.drop_asset_files(paths, None, window, cx)
            }))
            .child(Input::new(&self.assets.destination))
            .child(
                Button::new("add-asset")
                    .debug_selector(|| "add-asset".into())
                    .label("Add File…")
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.pick_asset(None, window, cx))),
            )
            .children(self.assets.status.iter().cloned().map(Label::new));
        if let Some((path, bytes)) = selected {
            let old = path.to_owned();
            let replacement = old.clone();
            let move_path = old.clone();
            let preview_bytes = bytes.clone();
            panel = panel
                .child(Label::new(format!("{path} · {} bytes", bytes.len())))
                .child(
                    Button::new("preview-asset")
                        .label("Preview")
                        .small()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.preview_asset(preview_bytes.clone(), window, cx)
                        })),
                )
                .child(
                    Button::new("replace-asset")
                        .label("Replace File…")
                        .small()
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_asset(Some(replacement.clone()), window, cx)
                        })),
                )
                .child(
                    Button::new("move-asset")
                        .label("Move to Relative Path")
                        .small()
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let dest = this.assets.destination.read(cx).value().trim().to_string();
                            if !this.projects.edits_blocked()
                                && !this.assets.picking
                                && dest != move_path
                            {
                                this.apply_asset(Some(&move_path), dest, None, cx);
                            }
                        })),
                )
                .child(Label::new("Moving a file does not rewrite LaTeX paths."));
            if let Some((_, preview)) = self
                .assets
                .preview
                .as_ref()
                .filter(|(source, _)| Arc::ptr_eq(source, &bytes))
            {
                panel = match preview {
                    Preview::Image(image) => panel.child(img(image.clone()).w_full().h(px(140.))),
                    Preview::Text(text) => {
                        panel.child(div().whitespace_normal().child(text.clone()))
                    }
                };
            }
            panel = panel.child(Label::new("Used in"));
            match audit.used.get(path) {
                Some(locations) => {
                    panel = panel.children(locations.iter().cloned().map(Label::new))
                }
                None => panel = panel.child(Label::new("No literal uses found.")),
            }
        }
        if !audit.missing.is_empty() {
            panel = panel
                .child(Label::new("Paths not found in the bundle (first 100)"))
                .children(
                    audit
                        .missing
                        .iter()
                        .cloned()
                        .map(|message| div().child(message)),
                );
        }
        let mut assets = bundle.into_iter().flat_map(Bundle::assets).peekable();
        if assets.peek().is_none() {
            panel = panel.child(Label::new("No assets bundled yet."));
        }
        panel.children(assets.enumerate().map(|(index, (path, _))| {
            let path = path.to_owned();
            let listed_path = path.clone();
            let drag = AssetDrag {
                project: self.assets.destination.entity_id(),
                path: path.clone(),
            };
            let title = path.clone();
            div()
                .id(("drag-asset", index))
                .cursor_grab()
                .on_drag(drag, move |_, _, _, cx| {
                    cx.new(|_| AssetDragPreview(title.clone()))
                })
                .child(
                    Button::new(("select-asset", index))
                        .debug_selector(move || format!("asset-row-{index}"))
                        .small()
                        .ghost()
                        .label(listed_path)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.assets.selected = Some(path.clone());
                            this.assets.preview = None;
                            this.assets.status = None;
                            cx.notify();
                        })),
                )
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_finds_literal_asset_uses_in_main_and_companions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("figures")).unwrap();
        std::fs::write(root.join("figures/plot.png"), []).unwrap();
        std::fs::write(root.join("refs.bib"), b"@book{x,title={X}}").unwrap();
        std::fs::write(
            root.join("part.tex"),
            r"\includegraphics[width=2cm]{./figures/plot}",
        )
        .unwrap();
        std::fs::write(
            root.join("main.tex"),
            r"\documentclass{article}
\addbibresource{refs.bib}
\begin{document}
% \includegraphics{ignore}
\verb|\input{ignore}|
\input{part}
\lstinputlisting{data/missing.csv}
\includegraphics{\computed}
\end{document}",
        )
        .unwrap();
        let document = crate::latex_project::import(root).unwrap();
        let result = audit(&document);
        assert_eq!(
            result.used["figures/plot.png"],
            ["part.tex:1 (\\includegraphics)"]
        );
        assert_eq!(result.used["part.tex"], ["main.tex:6 (\\input)"]);
        assert_eq!(
            result.missing,
            ["data/missing.csv — main.tex:7 (\\lstinputlisting)"]
        );
    }
}
