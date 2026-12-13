use std::{cell::RefCell, collections::BTreeMap, io::Cursor, path::Path, sync::Arc};

use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, EntityId, ExternalPaths, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    RenderImage, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        label::Label,
        menu::PopupMenuItem,
        scroll::ScrollableElement as _,
    },
    div, img,
    prelude::FluentBuilder as _,
    px,
};
use image::{Frame, ImageFormat, ImageReader, Limits};

use super::{
    Workspace,
    latex_symbols::asset_paths,
    menus::{Menu, context_menu},
    writing_ui::SourceDrop,
};
use crate::{
    document::Document,
    latex_project::{Bundle, read_asset},
};

#[derive(Clone)]
pub(super) struct AssetDrag {
    project: EntityId,
    pub(super) path: String,
}

impl AssetDrag {
    fn menu(&self, view: &WeakEntity<Workspace>, busy: bool, cx: &App) -> Menu {
        let copy = self.clone();
        let copy_view = view.clone();
        let menu = Menu::new().item(
            PopupMenuItem::new("Copy relative path")
                .icon(IconName::Copy)
                .on_click(move |_, _, cx| {
                    if copy_view
                        .upgrade()
                        .is_some_and(|view| view.read(cx).has_asset_drag(&copy))
                    {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.path.clone()));
                    }
                }),
        );
        let Some(bytes) = view
            .upgrade()
            .and_then(|view| view.read(cx).asset_for_row(self))
            .filter(|bytes| {
                preview_image_format(bytes).is_some_and(|format| format.reading_enabled())
            })
        else {
            return menu;
        };
        let view = view.clone();
        let row = self.clone();
        menu.item(
            PopupMenuItem::new("Preview image")
                .icon(IconName::Eye)
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if !this.projects.edits_blocked()
                            && !this.assets.picking
                            && this
                                .asset_for_row(&row)
                                .is_some_and(|current| Arc::ptr_eq(&current, &bytes))
                        {
                            this.select_asset(row.path.clone(), cx);
                            this.preview_asset(bytes.clone(), window, cx);
                        }
                    });
                }),
        )
    }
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
            destination: cx
                .new(|cx| InputState::new(window, cx).placeholder("e.g. figures/plot.png")),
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

fn preview_image_format(bytes: &[u8]) -> Option<ImageFormat> {
    match image::guess_format(bytes).ok()? {
        format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP) => {
            Some(format)
        }
        _ => None,
    }
}

fn preview(bytes: &[u8]) -> Preview {
    if let Some(format) = preview_image_format(bytes) {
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
        self.asset_for_row(drag).is_some()
    }

    fn asset_for_row(&self, row: &AssetDrag) -> Option<Arc<[u8]>> {
        if self.assets.destination.entity_id() != row.project {
            return None;
        }
        self.history
            .document()
            .latex_project
            .as_ref()?
            .asset(&row.path)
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

    fn select_asset(&mut self, path: String, cx: &mut Context<Self>) {
        self.assets.selected = Some(path);
        self.assets.preview = None;
        self.assets.status = None;
        cx.notify();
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
        let muted = cx.theme().muted_foreground;
        let divider = cx.theme().sidebar_border;
        let mut panel = div()
            .debug_selector(|| "assets-panel".into())
            .size_full()
            .overflow_y_scrollbar()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .on_drop(cx.listener(|view, paths: &ExternalPaths, window, cx| {
                view.drop_asset_files(paths, None, window, cx)
            }))
            .child(
                Button::new("add-asset")
                    .debug_selector(|| "add-asset".into())
                    .label("Add File…")
                    .icon(IconName::Plus)
                    .small()
                    .outline()
                    .self_start()
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.pick_asset(None, window, cx))),
            )
            .children(
                self.assets
                    .status
                    .iter()
                    .cloned()
                    .map(|message| Label::new(message).text_xs().text_color(muted)),
            );
        let mut assets = bundle.into_iter().flat_map(Bundle::assets).peekable();
        let empty = assets.peek().is_none();
        if empty {
            panel = panel.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .py_2()
                    .border_t_1()
                    .border_color(divider)
                    .child(Label::new("No files yet").text_sm().font_weight(FontWeight::MEDIUM))
                    .child(
                        Label::new("Choose Add File or drop files from Finder here. Drag a bundled file into the editor to use it in LaTeX.")
                            .text_xs()
                            .text_color(muted),
                    ),
            );
        } else {
            let rows = assets.enumerate().map(|(index, (path, _))| {
                let path = path.to_owned();
                let listed_path = path.clone();
                let selected = self.assets.selected.as_deref() == Some(path.as_str());
                let drag = AssetDrag {
                    project: self.assets.destination.entity_id(),
                    path: path.clone(),
                };
                let title = path.clone();
                let row = drag.clone();
                let view = cx.entity().downgrade();
                let element = div()
                    .id(("drag-asset", index))
                    .cursor_grab()
                    .on_drag(drag, move |_, _, _, cx| {
                        cx.new(|_| AssetDragPreview(title.clone()))
                    })
                    .child(
                        Button::new(("select-asset", index))
                            .debug_selector(move || format!("asset-row-{index}"))
                            .small()
                            .w_full()
                            .min_w_0()
                            .ghost()
                            .selected(selected)
                            .when(selected, |button| button.bg(cx.theme().list_active))
                            .accessibility_label(listed_path.clone())
                            .tooltip(format!("{listed_path} · Drag into the editor to use"))
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_left()
                                    .truncate()
                                    .child(listed_path),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_asset(path.clone(), cx);
                            })),
                    );
                context_menu(element, move |_, cx| row.menu(&view, busy, cx))
            });
            panel = panel.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_t_1()
                    .border_color(divider)
                    .pt_2()
                    .child(
                        Label::new("Bundled files")
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(
                        div()
                            .max_h(px(180.))
                            .overflow_y_scrollbar()
                            .id("bundled-asset-rows")
                            .children(rows),
                    ),
            );
        }
        if let Some((path, bytes)) = selected.as_ref() {
            let replacement = (*path).to_owned();
            let preview_bytes = bytes.clone();
            panel = panel
                .child(
                    div()
                        .border_t_1()
                        .border_color(divider)
                        .pt_2()
                        .child(
                            Label::new((*path).to_owned())
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .truncate(),
                        )
                        .child(
                            Label::new(format!("{} bytes", bytes.len()))
                                .text_xs()
                                .text_color(muted),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            Button::new("preview-asset")
                                .label("Preview")
                                .xsmall()
                                .outline()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.preview_asset(preview_bytes.clone(), window, cx)
                                })),
                        )
                        .child(
                            Button::new("replace-asset")
                                .label("Replace File…")
                                .xsmall()
                                .ghost()
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.pick_asset(Some(replacement.clone()), window, cx)
                                })),
                        ),
                );
            if let Some((_, preview)) = self
                .assets
                .preview
                .as_ref()
                .filter(|(source, _)| Arc::ptr_eq(source, bytes))
            {
                panel = match preview {
                    Preview::Image(image) => panel.child(img(image.clone()).w_full().h(px(140.))),
                    Preview::Text(text) => {
                        panel.child(div().whitespace_normal().child(text.clone()))
                    }
                };
            }
            let uses = div().child(Label::new("Used in").text_xs().text_color(muted));
            panel = panel.child(match audit.used.get(*path) {
                Some(locations) => uses.children(locations.iter().cloned().enumerate().map(
                    |(index, location)| {
                        Label::new(location)
                            .id(("asset-use", index))
                            .text_xs()
                            .text_color(muted)
                    },
                )),
                None => uses.child(
                    Label::new("No literal uses found.")
                        .text_xs()
                        .text_color(muted),
                ),
            });
        }
        panel = panel.child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_1()
                .border_t_1()
                .border_color(divider)
                .pt_2()
                .child(
                    Label::new("Relative path")
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM),
                )
                .child(
                    Input::new(&self.assets.destination)
                        .small()
                        .aria_label("Relative path"),
                )
                .child(
                    Label::new("Leave blank to add a file using its original name.")
                        .text_xs()
                        .text_color(muted),
                )
                .when_some(selected, |section, (path, _)| {
                    let move_path = path.to_owned();
                    section
                        .child(
                            Button::new("move-asset")
                                .label("Move to Relative Path")
                                .xsmall()
                                .ghost()
                                .self_start()
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let dest =
                                        this.assets.destination.read(cx).value().trim().to_string();
                                    if !this.projects.edits_blocked()
                                        && !this.assets.picking
                                        && dest != move_path
                                    {
                                        this.apply_asset(Some(&move_path), dest, None, cx);
                                    }
                                })),
                        )
                        .child(
                            Label::new("Moving a file does not rewrite LaTeX paths.")
                                .text_xs()
                                .text_color(muted),
                        )
                }),
        );
        if !audit.missing.is_empty() {
            panel = panel.child(
                div()
                    .border_t_1()
                    .border_color(divider)
                    .pt_2()
                    .text_xs()
                    .text_color(muted)
                    .child("Paths not found in the bundle (first 100)")
                    .children(
                        audit
                            .missing
                            .iter()
                            .cloned()
                            .map(|message| div().child(message)),
                    ),
            );
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn sidebar_row_menus_act_on_the_clicked_item(app: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, MouseButton, VisualTestContext, WindowOptions};
        use gpui_kit::component::WindowExt as _;

        app.background_executor.allow_parking();
        let data = tempfile::tempdir().unwrap();
        let mut png = Cursor::new(Vec::new());
        image::RgbaImage::new(1, 1)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let assets = Bundle::update_asset(
            None,
            None,
            "figures/plot.png".into(),
            Some(png.into_inner()),
        )
        .unwrap();
        let assets = Bundle::update_asset(
            Some(&assets),
            None,
            "notes.txt".into(),
            Some(b"Notes".to_vec()),
        )
        .unwrap();
        let mut document = Document::new();
        document.latex_project = Some(
            Bundle::with_bibtex(
                Some(&assets),
                crate::latex_project::MANAGED_BIBTEX.into(),
                "@book{first,title={First}}\n@book{second,title={Second}}".into(),
            )
            .unwrap(),
        );
        let root = data.path().to_path_buf();
        let (window, workspace) = app.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = Workspace::with_projects(
                        super::super::Projects::in_directory(root),
                        Default::default(),
                        window,
                        cx,
                    );
                    view.replace_document(document, window, cx);
                    view
                })
            })
            .unwrap()
        });
        let mut cx = VisualTestContext::from_window(window, app);
        let click = |cx: &mut VisualTestContext, selector| {
            let position = cx.debug_bounds(selector).unwrap().center();
            cx.simulate_click(position, Modifiers::default());
        };
        let choose = |cx: &mut VisualTestContext, selector, keys| {
            let position = cx.debug_bounds(selector).unwrap().center();
            cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
            cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
            cx.run_until_parked();
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
        };
        let clipboard = || {
            app.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap()
        };

        click(&mut cx, "assets-tab");
        click(&mut cx, "asset-row-1");
        choose(&mut cx, "asset-row-0", "down enter");
        assert_eq!(clipboard(), "figures/plot.png");
        workspace.read_with(&cx, |view, _| {
            assert_eq!(view.assets.selected.as_deref(), Some("notes.txt"));
        });
        choose(&mut cx, "asset-row-0", "down down enter");
        workspace.read_with(&cx, |view, _| {
            assert_eq!(view.assets.selected.as_deref(), Some("figures/plot.png"));
            assert!(matches!(view.assets.preview, Some((_, Preview::Image(_)))));
        });

        click(&mut cx, "references-tab");
        choose(&mut cx, "reference-entry-1", "down enter");
        assert_eq!(clipboard(), "second");
        choose(&mut cx, "reference-entry-1", "down down enter");
        cx.update(|window, cx| assert!(window.has_active_dialog(cx)));
    }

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
