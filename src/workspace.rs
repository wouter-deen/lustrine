use std::{cell::RefCell, rc::Rc, sync::Arc};

use tokio::sync::oneshot;

use gpui_kit::{
    AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon, Sizable as _, TitleBar,
        alert::Alert,
        button::{Button, ButtonVariants as _},
        empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle},
        input::{InputEvent, Textarea, TextareaState},
        resizable::{h_resizable, resizable_panel},
        scroll::ScrollableElement as _,
        sidebar::{Sidebar, SidebarMenu, SidebarToggleButton},
        toolbar::Toolbar,
    },
    div,
    prelude::FluentBuilder as _,
    px, rgb,
};

use crate::{
    engine,
    render::Page,
    theme::{ACCENT, BACKGROUND, BORDER, ELEVATED, MUTED_TEXT, SECONDARY_TEXT, SURFACE, TEXT},
};

const SIDEBAR_WIDTH: Pixels = px(184.);
const MIN_EDITOR_WIDTH: Pixels = px(340.);
const MIN_PREVIEW_WIDTH: Pixels = px(260.);
const DRAFT_TITLE: &str = "Sample draft";
const SAMPLE: &str = include_str!("../fixtures/first-typesetting.tex");

pub(crate) struct Workspace {
    draft: Entity<TextareaState>,
    sidebar_open: bool,
    preview: Preview,
    source_changed: bool,
    flight: Rc<RefCell<Option<Compilation>>>,
    _draft_events: Subscription,
}

struct Compilation {
    cancel: oneshot::Sender<()>,
    done: oneshot::Receiver<()>,
}

enum Preview {
    Empty,
    Running,
    Ready {
        page: Arc<Page>,
        total: usize,
        wall_ms: u64,
    },
    Failed(String),
}

impl Workspace {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = cx.new(|cx| TextareaState::new(window, cx).default_value(SAMPLE));
        let draft_events = cx.subscribe(&draft, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                match this.preview {
                    Preview::Empty => return,
                    Preview::Failed(_) => this.preview = Preview::Empty,
                    _ => this.source_changed = true,
                }
                cx.notify();
            }
        });
        let flight = Rc::new(RefCell::new(None::<Compilation>));
        let shutdown_flight = flight.clone();
        // The last window can be released before AppKit delivers the quit event.
        gpui_kit::App::on_app_quit(cx, move |_| {
            let flight = shutdown_flight.borrow_mut().take();
            async move {
                if let Some(flight) = flight {
                    let _ = flight.cancel.send(());
                    let _ = flight.done.await;
                }
            }
        })
        .detach();
        Self {
            draft,
            sidebar_open: true,
            preview: Preview::Empty,
            source_changed: false,
            flight,
            _draft_events: draft_events,
        }
    }

    fn typeset(&mut self, cx: &mut Context<Self>) {
        if matches!(self.preview, Preview::Running) {
            return;
        }
        let source = self.draft.read(cx).value().to_string();
        self.preview = Preview::Running;
        self.source_changed = false;
        cx.notify();

        let (cancel, canceled) = oneshot::channel();
        let (complete, done) = oneshot::channel();
        self.flight.replace(Some(Compilation { cancel, done }));
        let job = cx.background_executor().spawn(async move {
            let _complete = complete;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("Cannot start the typesetting worker: {e}"))?;
            let layout = runtime.block_on(async {
                tokio::select! {
                    biased;
                    _ = canceled => Err("Typesetting canceled.".into()),
                    result = engine::typeset(source) => result,
                }
            })?;
            Ok(Preview::Ready {
                page: Arc::new(Page::decode(layout.first_page)?),
                total: layout.pages_total,
                wall_ms: layout.wall_ms,
            })
        });
        cx.spawn(async move |view, cx| {
            let result = job.await.unwrap_or_else(Preview::Failed);
            let _ = view.update(cx, |this, cx| {
                this.flight.take();
                this.preview = if this.source_changed && matches!(result, Preview::Failed(_)) {
                    Preview::Empty
                } else {
                    result
                };
                cx.notify();
            });
        })
        .detach();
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
        let running = matches!(self.preview, Preview::Running);
        let body = match &self.preview {
            Preview::Empty => preview_notice(
                "Ready to typeset",
                "Run the sample or edit the source. Only typeset LaTeX you trust.",
            )
            .into_any_element(),
            Preview::Running => preview_notice(
                "Typesetting…",
                "rtex is compiling this snapshot with LuaLaTeX.",
            )
            .into_any_element(),
            Preview::Failed(error) => div()
                .size_full()
                .overflow_y_scrollbar()
                .p_3()
                .child(Alert::error("typeset-error", error.clone()).title("Could not preview"))
                .into_any_element(),
            Preview::Ready { page, .. } => page.canvas().into_any_element(),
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
                    div().debug_selector(|| "typeset-control".into()).child(
                        Button::new("typeset")
                            .primary()
                            .small()
                            .label("Typeset")
                            .loading(running)
                            .on_click(cx.listener(|this, _, _, cx| this.typeset(cx))),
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
                    .child(body),
            )
    }

    fn preview_status(&self) -> String {
        match &self.preview {
            Preview::Ready { .. } if self.source_changed => "Source changed · Typeset again".into(),
            Preview::Ready { total, wall_ms, .. } => {
                format!("Page 1 of {total} · rtex {wall_ms} ms")
            }
            Preview::Failed(_) => "Preview unavailable".into(),
            Preview::Running => "Typesetting…".into(),
            Preview::Empty => "First-page preview".into(),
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
