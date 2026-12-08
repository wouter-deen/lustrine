use std::{cell::RefCell, rc::Rc, thread};

use tokio::sync::{mpsc, oneshot, watch};

use gpui_kit::{
    AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, ScrollStrategy, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _, TitleBar, VirtualListScrollHandle,
        alert::Alert,
        button::{Button, ButtonVariants as _},
        empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle},
        input::{InputEvent, Textarea, TextareaState},
        resizable::{h_resizable, resizable_panel},
        scroll::{ScrollableElement as _, ScrollbarAxis},
        sidebar::{Sidebar, SidebarMenu, SidebarToggleButton},
        toolbar::Toolbar,
        v_virtual_list,
    },
    div, img,
    prelude::FluentBuilder as _,
    px, rgb, size,
};

use crate::{
    engine::Source,
    preview::{self, Drawing, Frame, PreparedPage, Timing, Update},
    theme::{ACCENT, BACKGROUND, BORDER, ELEVATED, MUTED_TEXT, SECONDARY_TEXT, SURFACE, TEXT},
};

const SIDEBAR_WIDTH: Pixels = px(184.);
const MIN_EDITOR_WIDTH: Pixels = px(340.);
const MIN_PREVIEW_WIDTH: Pixels = px(260.);
const DRAFT_TITLE: &str = "Sample draft";
const SAMPLE: &str = include_str!("../fixtures/realtime.tex");
const ZOOM: [f32; 7] = [0.50, 0.65, 0.75, 1.0, 1.25, 1.50, 2.0];
const DEFAULT_ZOOM: usize = 2;
const PAGE_GAP: Pixels = px(20.);

pub(crate) struct Workspace {
    draft: Entity<TextareaState>,
    sidebar_open: bool,
    frame: Option<Frame>,
    message: Option<String>,
    source_revision: u64,
    session: u64,
    zoom: usize,
    scroll: VirtualListScrollHandle,
    flight: Rc<RefCell<Option<Compilation>>>,
    stopping: Rc<RefCell<Vec<oneshot::Receiver<()>>>>,
    _draft_events: Subscription,
}

struct Compilation {
    source: watch::Sender<Source>,
    done: oneshot::Receiver<()>,
}

impl Workspace {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = cx.new(|cx| TextareaState::new(window, cx).default_value(SAMPLE));
        let draft_events = cx.subscribe(&draft, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.source_revision += 1;
                this.message = None;
                if let Some(flight) = this.flight.borrow().as_ref() {
                    flight.source.send_replace(this.source(cx));
                }
                cx.notify();
            }
        });
        let flight = Rc::new(RefCell::new(None::<Compilation>));
        let stopping = Rc::new(RefCell::new(Vec::new()));
        let shutdown_flight = flight.clone();
        let shutdown_stopping = stopping.clone();
        // The last window can be released before AppKit delivers the quit event.
        gpui_kit::App::on_app_quit(cx, move |_| {
            let mut pending = std::mem::take(&mut *shutdown_stopping.borrow_mut());
            if let Some(flight) = shutdown_flight.take() {
                drop(flight.source);
                pending.push(flight.done);
            }
            async move {
                for done in pending {
                    let _ = done.await;
                }
            }
        })
        .detach();
        Self {
            draft,
            sidebar_open: true,
            frame: None,
            message: None,
            source_revision: 0,
            session: 0,
            zoom: DEFAULT_ZOOM,
            scroll: VirtualListScrollHandle::new(),
            flight,
            stopping,
            _draft_events: draft_events,
        }
    }

    fn source(&self, cx: &gpui_kit::App) -> Source {
        Source {
            revision: self.source_revision,
            text: self.draft.read(cx).value().to_string(),
        }
    }

    fn toggle_live(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.session += 1;
        self.message = None;
        self.stopping
            .borrow_mut()
            .retain_mut(|done| matches!(done.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
        if let Some(flight) = self.flight.take() {
            drop(flight.source);
            self.stopping.borrow_mut().push(flight.done);
            cx.notify();
            return;
        }
        let session = self.session;
        let (source, input) = watch::channel(self.source(cx));
        let (complete, done) = oneshot::channel();
        let (output, mut rx) = mpsc::channel(8);
        let started = thread::Builder::new()
            .name("lustrine-typeset".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("Cannot start the typesetting worker: {e}"))
                    .and_then(|runtime| runtime.block_on(preview::run(input, output.clone())));
                let _ = output.blocking_send(Update::Stopped(result));
                let _ = complete.send(());
            });
        match started {
            Ok(_) => {
                self.flight.replace(Some(Compilation { source, done }));
            }
            Err(e) => {
                self.message = Some(format!("Cannot start live preview: {e}"));
                cx.notify();
                return;
            }
        }
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            while let Some(update) = rx.recv().await {
                let keep_listening = view.update_in(cx, |this, window, cx| {
                    if this.session != session {
                        return false;
                    }
                    this.receive(update, window);
                    cx.notify();
                    true
                });
                if !matches!(keep_listening, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn receive(&mut self, update: Update, window: &mut Window) {
        match update {
            Update::Frame(frame) => {
                if self
                    .frame
                    .as_ref()
                    .is_some_and(|shown| shown.revision > frame.revision)
                {
                    return;
                }
                if frame.revision == self.source_revision {
                    self.message = None;
                }
                if let Some(old) = &self.frame {
                    let retained: std::collections::HashSet<_> =
                        frame_images(&frame).map(|image| image.id).collect();
                    for image in frame_images(old).filter(|image| !retained.contains(&image.id)) {
                        let _ = window.drop_image(image.clone());
                    }
                }
                self.frame = Some(frame);
            }
            Update::Status { revision, message } if revision == self.source_revision => {
                self.message = (message != "Starting rtex…").then_some(message);
            }
            Update::Stopped(result) => {
                self.flight.take();
                if let Err(message) = result {
                    self.message = Some(message);
                }
            }
            _ => {}
        }
    }

    fn zoom_to(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.zoom == index || index >= ZOOM.len() {
            return;
        }
        if let Some(frame) = &self.frame {
            let offset = -self.scroll.offset().y;
            let mut bottom = px(0.);
            let anchor = frame.pages.iter().position(|page| {
                bottom += px(page.size.1 * ZOOM[self.zoom]) + PAGE_GAP;
                bottom > offset
            });
            if let Some(anchor) = anchor {
                self.scroll.scroll_to_item(anchor, ScrollStrategy::Top);
            }
        }
        self.zoom = index;
        cx.notify();
    }

    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let label = if self.sidebar_open {
            "Hide sidebar"
        } else {
            "Show sidebar"
        };

        TitleBar::new()
            .bg(rgb(BACKGROUND))
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .pr_2()
                    .child(
                        div().debug_selector(|| "sidebar-toggle".into()).child(
                            SidebarToggleButton::new()
                                .collapsed(!self.sidebar_open)
                                .accessibility_label(label)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sidebar_open = !this.sidebar_open;
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Lustrine"),
                    ),
            )
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        Sidebar::<SidebarMenu>::new("documents-sidebar")
            .collapsible(false)
            .w(SIDEBAR_WIDTH)
            .header(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED_TEXT))
                            .child("Documents"),
                    )
                    .child(
                        div().debug_selector(|| "scratch-document".into()).child(
                            Button::new("scratch-document")
                                .ghost()
                                .small()
                                .w_full()
                                .bg(rgb(ELEVATED))
                                .icon(symbol(IconName::FileText, 15., ACCENT))
                                .label(DRAFT_TITLE)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.draft.update(cx, |draft, cx| draft.focus(window, cx));
                                })),
                        ),
                    ),
            )
    }

    fn editor(&self) -> impl IntoElement {
        div()
            .debug_selector(|| "editor-pane".into())
            .overflow_hidden()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(BACKGROUND))
            .child(
                pane_bar("LaTeX source").child(
                    Toolbar::new("formatting").disabled(true).px_0().content(
                        div()
                            .ml_1()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED_TEXT))
                            .child("Formatting unavailable"),
                    ),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px_6()
                    .pt_8()
                    .pb_6()
                    .child(
                        div()
                            .px_2()
                            .text_size(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(DRAFT_TITLE),
                    )
                    .child(
                        Textarea::new(&self.draft)
                            .aria_label("LaTeX scratch source")
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .bg(rgb(BACKGROUND))
                            .text_size(px(15.)),
                    ),
            )
    }

    fn preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.flight.borrow().is_some();
        let body = match &self.frame {
            Some(frame) => self.pages(frame, cx).into_any_element(),
            None if running => preview_notice("Building preview…", "rtex is starting LuaLaTeX. You can keep editing.").into_any_element(),
            None => preview_notice("Live preview is paused", "Start it to typeset the sample and follow your edits. Only typeset LaTeX you trust.").into_any_element(),
        };
        div()
            .debug_selector(|| "preview-pane".into())
            .overflow_hidden()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .bg(rgb(SURFACE))
            .child(
                pane_bar("Preview").child(
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .when(self.frame.is_some(), |bar| {
                            bar.child(self.zoom_controls(cx))
                        })
                        .child(
                            div().debug_selector(|| "typeset-control".into()).child(
                                Button::new("typeset")
                                    .xsmall()
                                    .when(running, |button| button.ghost().label("Pause"))
                                    .when(!running, |button| button.primary().label("Start live"))
                                    .tooltip(
                                        "Only typeset LaTeX you trust. LuaLaTeX is not sandboxed.",
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_live(window, cx)
                                    })),
                            ),
                        ),
                ),
            )
            .when_some(self.message.as_ref(), |pane, message| {
                pane.child(
                    div()
                        .max_h(px(136.))
                        .flex_shrink_0()
                        .overflow_y_scrollbar()
                        .p_2()
                        .child(
                            Alert::warning("live-diagnostic", message.clone())
                                .title("Typesetting status"),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(body),
            )
    }

    fn zoom_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let down = self.zoom.saturating_sub(1);
        let up = self.zoom + 1;
        div()
            .flex()
            .items_center()
            .child(
                Button::new("zoom-out")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Minus)
                    .accessibility_label("Zoom out")
                    .disabled(self.zoom == 0)
                    .on_click(cx.listener(move |this, _, _, cx| this.zoom_to(down, cx))),
            )
            .child(
                Button::new("reset-zoom")
                    .ghost()
                    .xsmall()
                    .label(format!("{:.0}%", ZOOM[self.zoom] * 100.0))
                    .tooltip("Reset preview zoom")
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_to(DEFAULT_ZOOM, cx))),
            )
            .child(
                Button::new("zoom-in")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .accessibility_label("Zoom in")
                    .disabled(up == ZOOM.len())
                    .on_click(cx.listener(move |this, _, _, cx| this.zoom_to(up, cx))),
            )
    }

    fn pages(&self, frame: &Frame, cx: &Context<Self>) -> impl IntoElement {
        let pages = frame.pages.clone();
        let revision = self.source_revision;
        let scale = ZOOM[self.zoom];
        let row_width = pages
            .iter()
            .fold(self.scroll.bounds().size.width, |width, page| {
                width.max(px(page.size.0 * scale) + PAGE_GAP * 2.)
            });
        let item_sizes = Rc::new(
            pages
                .iter()
                .map(|page| size(row_width, px(page.size.1 * scale) + PAGE_GAP))
                .collect(),
        );
        div()
            .size_full()
            .child(
                v_virtual_list(
                    cx.entity(),
                    "preview-pages",
                    item_sizes,
                    move |_, range, _, _| {
                        range
                            .map(|index| {
                                preview_page(index, &pages[index], row_width, scale, revision)
                            })
                            .collect()
                    },
                )
                .track_scroll(&self.scroll),
            )
            .scrollbar(&self.scroll, ScrollbarAxis::Both)
    }

    fn preview_status(&self) -> String {
        let running = self.flight.borrow().is_some();
        let Some(frame) = &self.frame else {
            return if running {
                "Starting live preview…"
            } else {
                "Preview paused"
            }
            .into();
        };
        if !running {
            return "Paused · Last rendered preview".into();
        }
        if self.message.is_some() && self.source_revision != frame.revision {
            return "Showing last rendered preview".into();
        }
        if self.source_revision != frame.revision {
            return "Updating · Last rendered preview".into();
        }
        match frame.timing {
            Timing::Paragraph { total_us, .. } => format!(
                "Live paragraph · rtex {:.1} ms · Layout pending",
                total_us as f64 / 1000.
            ),
            Timing::Layout { wall_ms, converged } => {
                let state = if converged {
                    ""
                } else {
                    " · Rechecking layout"
                };
                format!("{} pages · rtex {wall_ms} ms{state}", frame.pages.len())
            }
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_size(px(13.))
            .child(self.title_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(self.sidebar_open, |row| row.child(self.sidebar(cx)))
                    .child(
                        div().flex_1().min_w_0().min_h_0().child(
                            h_resizable("writing-split")
                                .child(
                                    resizable_panel()
                                        .size(px(520.))
                                        .size_range(MIN_EDITOR_WIDTH..Pixels::MAX)
                                        .child(self.editor()),
                                )
                                .child(
                                    resizable_panel()
                                        .size_range(MIN_PREVIEW_WIDTH..Pixels::MAX)
                                        .child(self.preview(cx)),
                                ),
                        ),
                    ),
            )
            .child(
                div()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .px_3()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED_TEXT))
                    .child("Scratch draft · Closing the window discards changes")
                    .child(self.preview_status()),
            )
    }
}

fn frame_images(frame: &Frame) -> impl Iterator<Item = &std::sync::Arc<gpui_kit::RenderImage>> {
    frame.pages.iter().flat_map(|page| match &page.drawing {
        Drawing::Native(page) => page.images(),
        Drawing::Pdf { image, .. } => std::slice::from_ref(image),
        Drawing::Unavailable(_) => &[],
    })
}

fn preview_page(
    index: usize,
    page: &PreparedPage,
    row_width: Pixels,
    scale: f32,
    source_revision: u64,
) -> gpui_kit::Div {
    let (width, height) = (px(page.size.0 * scale), px(page.size.1 * scale));
    let content = match &page.drawing {
        Drawing::Native(page) => page.at_scale(scale).into_any_element(),
        Drawing::Pdf { image, revision } => div()
            .size_full()
            .bg(rgb(0xffffff))
            .child(img(image.clone()).size_full())
            .child(
                div()
                    .absolute()
                    .bottom_2()
                    .right_2()
                    .rounded_sm()
                    .bg(rgb(SURFACE))
                    .px_2()
                    .text_size(px(11.))
                    .child(if *revision == source_revision {
                        "PDF fallback"
                    } else {
                        "Older PDF preview"
                    }),
            )
            .into_any_element(),
        Drawing::Unavailable(reason) => div()
            .size_full()
            .p_3()
            .child(
                Alert::warning(("unavailable-page", index), reason.clone())
                    .title(format!("Page {} unavailable", index + 1)),
            )
            .into_any_element(),
    };
    div()
        .w(row_width)
        .min_w_full()
        .h(height + PAGE_GAP)
        .flex()
        .justify_center()
        .items_center()
        .child(
            div()
                .relative()
                .flex_shrink_0()
                .w(width)
                .h(height)
                .child(content),
        )
}

fn preview_notice(title: &'static str, description: &'static str) -> Empty {
    Empty::new().header(
        EmptyHeader::new()
            .media(EmptyMedia::new().child(symbol(IconName::BookOpen, 24., MUTED_TEXT)))
            .title(EmptyTitle::new().child(title))
            .description(EmptyDescription::new().child(description)),
    )
}

fn pane_bar(label: &'static str) -> gpui_kit::Div {
    div()
        .h(px(40.))
        .flex_shrink_0()
        .flex()
        .justify_between()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(rgb(BORDER))
        .px_4()
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(SECONDARY_TEXT))
                .child(label),
        )
}

fn symbol(icon: IconName, size: f32, color: u32) -> Icon {
    Icon::new(icon).size(px(size)).text_color(rgb(color))
}

#[cfg(all(test, debug_assertions))]
mod tests;
