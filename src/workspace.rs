use std::{cell::RefCell, rc::Rc, thread};

use tokio::sync::{mpsc, oneshot, watch};
use uuid::Uuid;

mod projects;
use projects::Projects;

use gpui_kit::{
    AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, PromptLevel, Render, ScrollStrategy, Styled as _, Subscription,
    Window,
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
        v_virtual_list,
    },
    div, img,
    prelude::FluentBuilder as _,
    px, rgb, size,
};

use crate::{
    document::{Block, BlockKind, Document, FontSize, History, Template},
    engine::Source,
    preview::{self, Drawing, Frame, PreparedPage, Timing, Update},
    theme::{ACCENT, BACKGROUND, BORDER, ELEVATED, MUTED_TEXT, SECONDARY_TEXT, SURFACE, TEXT},
};

const SIDEBAR_WIDTH: Pixels = px(184.);
const MIN_EDITOR_WIDTH: Pixels = px(340.);
const MIN_PREVIEW_WIDTH: Pixels = px(260.);

const ZOOM: [f32; 7] = [0.50, 0.65, 0.75, 1.0, 1.25, 1.50, 2.0];
const DEFAULT_ZOOM: usize = 2;
const PAGE_GAP: Pixels = px(20.);

pub(crate) struct Workspace {
    history: History,
    projects: Projects,
    target: EditTarget,
    draft: Entity<TextareaState>,
    trusted: bool,
    trust_pending: bool,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditTarget {
    Block(Uuid),
    Title,
    Author,
    Preamble,
}

impl EditTarget {
    fn initial(document: &Document) -> Self {
        document
            .blocks
            .first()
            .map_or(Self::Title, |block| Self::Block(block.id))
    }

    fn label(self, document: &Document) -> &'static str {
        match self {
            Self::Title => "Title",
            Self::Author => "Author",
            Self::Preamble => "Custom preamble (LaTeX)",
            Self::Block(id) => document
                .blocks
                .iter()
                .find(|block| block.id == id)
                .map_or("Block", |block| block_label(block.kind)),
        }
    }

    fn text_mut(self, document: &mut Document) -> Option<&mut String> {
        match self {
            Self::Title => Some(&mut document.title),
            Self::Author => Some(&mut document.author),
            Self::Preamble => Some(&mut document.preamble),
            Self::Block(id) => document
                .blocks
                .iter_mut()
                .find(|block| block.id == id)
                .map(|block| &mut block.text),
        }
    }

    fn text(self, document: &Document) -> &str {
        match self {
            Self::Title => &document.title,
            Self::Author => &document.author,
            Self::Preamble => &document.preamble,
            Self::Block(id) => document
                .blocks
                .iter()
                .find(|block| block.id == id)
                .map_or("", |block| block.text.as_str()),
        }
    }
}

struct Compilation {
    source: watch::Sender<Source>,
    done: oneshot::Receiver<()>,
}

impl Workspace {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_projects(Projects::new(), window, cx)
    }

    fn with_projects(projects: Projects, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let document = Document::example();
        let target = EditTarget::initial(&document);
        let (draft, draft_events) = Self::field(target.text(&document), window, cx);
        projects.refresh(window, cx);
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
            history: History::new(document),
            projects,
            target,
            draft,
            trusted: true,
            trust_pending: false,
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

    fn field(
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextareaState>, Subscription) {
        let draft = cx.new(|cx| TextareaState::new(window, cx).default_value(value));
        let events = cx.subscribe_in(
            &draft,
            window,
            |this, draft, event: &InputEvent, window, cx| {
                if !matches!(event, InputEvent::Change) || *draft != this.draft {
                    return;
                }
                if this.projects.edits_blocked() {
                    this.set_target(this.target, true, window, cx);
                    return;
                }
                let value = draft.read(cx).value().to_string();
                let target = this.target;
                if value == target.text(this.history.document()) {
                    return;
                }
                if !this.edit(
                    |document| {
                        if let Some(text) = target.text_mut(document) {
                            *text = value;
                        }
                    },
                    cx,
                ) {
                    this.set_target(target, true, window, cx);
                }
            },
        );
        (draft, events)
    }

    fn set_target(
        &mut self,
        target: EditTarget,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.target = target;
        (self.draft, self._draft_events) =
            Self::field(target.text(self.history.document()), window, cx);
        if focus {
            self.draft.update(cx, |draft, cx| draft.focus(window, cx));
        }
        cx.notify();
    }

    fn edit(&mut self, change: impl FnOnce(&mut Document), cx: &mut Context<Self>) -> bool {
        if self.projects.edits_blocked() {
            return false;
        }
        match self.history.edit(change) {
            Ok(true) => {
                self.document_changed(cx);
                true
            }
            Ok(false) => false,
            Err(error) => {
                self.projects.notice = Some(error);
                cx.notify();
                false
            }
        }
    }

    fn document_changed(&mut self, cx: &mut Context<Self>) {
        self.source_revision += 1;
        self.message = None;
        if let Some(flight) = self.flight.borrow().as_ref() {
            flight.source.send_replace(self.source());
        }
        self.autosave_document(cx);
    }

    fn history_step(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.edits_blocked()
            || !(if redo {
                self.history.redo()
            } else {
                self.history.undo()
            })
        {
            return;
        }
        let document = self.history.document();
        let target = match self.target {
            EditTarget::Block(id) if !document.blocks.iter().any(|block| block.id == id) => {
                EditTarget::initial(document)
            }
            target => target,
        };
        self.set_target(target, false, window, cx);
        self.document_changed(cx);
    }

    fn add_block(&mut self, kind: BlockKind, window: &mut Window, cx: &mut Context<Self>) {
        let block = Block::new(kind);
        let target = EditTarget::Block(block.id);
        let selected = self.target;
        if self.edit(
            move |document| {
                let at = document
                    .blocks
                    .iter()
                    .position(|block| EditTarget::Block(block.id) == selected)
                    .map_or(document.blocks.len(), |index| index + 1);
                document.blocks.insert(at, block);
            },
            cx,
        ) {
            self.set_target(target, true, window, cx);
        }
    }

    fn remove_block(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self
            .history
            .document()
            .blocks
            .iter()
            .position(|block| block.id == id)
        else {
            return;
        };
        if self.edit(
            |document| {
                document.blocks.remove(index);
            },
            cx,
        ) {
            let blocks = &self.history.document().blocks;
            let target = blocks
                .get(index)
                .or_else(|| blocks.last())
                .map_or(EditTarget::Title, |block| EditTarget::Block(block.id));
            self.set_target(target, false, window, cx);
        }
    }

    fn replace_document(
        &mut self,
        document: Document,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Invalidate queued replies before resetting the source revision. A late
        // frame from the old session must never become the new document's preview.
        self.session += 1;
        self.stop_worker();
        if let Some(frame) = self.frame.take() {
            for image in frame_images(&frame) {
                let _ = window.drop_image(image.clone());
            }
        }
        self.scroll = VirtualListScrollHandle::new();
        self.source_revision = 0;
        self.message = None;
        self.trusted = false;
        self.trust_pending = false;
        let target = EditTarget::initial(&document);
        self.history = History::new(document);
        self.set_target(target, false, window, cx);
    }

    fn source(&self) -> Source {
        Source {
            revision: self.source_revision,
            text: self.history.document().generate().source,
        }
    }

    fn stop_worker(&mut self) -> bool {
        self.stopping
            .borrow_mut()
            .retain_mut(|done| matches!(done.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
        if let Some(flight) = self.flight.take() {
            drop(flight.source);
            self.stopping.borrow_mut().push(flight.done);
            true
        } else {
            false
        }
    }

    fn toggle_live(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.edits_blocked() || self.trust_pending {
            return;
        }
        if !self.trusted {
            let session = self.session;
            self.trust_pending = true;
            let answer = window.prompt(
                PromptLevel::Warning,
                "Trust this document for live preview?",
                Some("Preview runs LuaLaTeX. Even with shell escape disabled, LaTeX can access files as your user."),
                &["Start Live Preview", "Cancel"],
                cx,
            );
            cx.spawn_in(window, async move |view, cx| {
                let confirmed = answer.await == Ok(0);
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.session != session {
                        return;
                    }
                    this.trust_pending = false;
                    if confirmed && !this.projects.edits_blocked() {
                        this.trusted = true;
                        this.start_or_pause(window, cx);
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        self.start_or_pause(window, cx);
    }

    fn start_or_pause(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session += 1;
        self.message = None;
        if self.stop_worker() {
            cx.notify();
            return;
        }
        let session = self.session;
        let (source, input) = watch::channel(self.source());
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
                    this.receive_for(session, update, window, cx)
                });
                if !matches!(keep_listening, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn receive_for(
        &mut self,
        session: u64,
        update: Update,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.session != session {
            return false;
        }
        self.receive(update, window);
        cx.notify();
        true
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
        let document = self.history.document();
        let busy = self.projects.edits_blocked();
        let mut contents = div()
            .flex()
            .flex_col()
            .w_full()
            .gap_1()
            .child(sidebar_label("Project"))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(
                        Button::new("new-project")
                            .ghost()
                            .xsmall()
                            .label("New")
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.new_project(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("open-project")
                            .ghost()
                            .xsmall()
                            .label("Open…")
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_project(window, cx)),
                            ),
                    ),
            )
            .child(
                div().debug_selector(|| "current-document".into()).child(
                    Button::new("current-document")
                        .ghost()
                        .small()
                        .w_full()
                        .bg(rgb(ELEVATED))
                        .icon(symbol(IconName::FileText, 15., ACCENT))
                        .label(short_label(document_title(document)))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.draft.update(cx, |draft, cx| draft.focus(window, cx));
                        })),
                ),
            );
        if !self.projects.recoveries.is_empty() {
            contents = contents.child(sidebar_label("Recovery drafts"));
            for (index, recovery) in self.projects.recoveries.iter().enumerate() {
                let id = recovery.id;
                let label = if recovery.title.trim().is_empty() {
                    "Untitled"
                } else {
                    &recovery.title
                };
                let location = recovery
                    .path
                    .as_ref()
                    .map_or_else(|| "Unsaved draft".into(), |path| path.display().to_string());
                contents = contents.child(
                    div()
                        .flex()
                        .items_center()
                        .min_w_0()
                        .gap_1()
                        .child(
                            Button::new(("recover", index))
                                .ghost()
                                .xsmall()
                                .flex_1()
                                .min_w_0()
                                .label(short_label(label))
                                .tooltip(location)
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.recover_document(id, window, cx)
                                })),
                        )
                        .child(
                            Button::new(("discard", index))
                                .ghost()
                                .xsmall()
                                .label("×")
                                .tooltip("Discard recovery draft")
                                .accessibility_label("Discard recovery draft")
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.discard_recovery(id, window, cx)
                                })),
                        ),
                );
            }
        }
        if !self.projects.recents.is_empty() {
            contents = contents.child(sidebar_label("Recent projects"));
            for (index, recent) in self.projects.recents.iter().enumerate() {
                let path = recent.path.clone();
                let label = if recent.title.trim().is_empty() {
                    path.file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or("Untitled")
                } else {
                    &recent.title
                };
                contents = contents.child(
                    Button::new(("recent", index))
                        .ghost()
                        .small()
                        .w_full()
                        .label(short_label(label))
                        .tooltip(path.display().to_string())
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_recent(path.clone(), window, cx)
                        })),
                );
            }
        }
        Sidebar::<SidebarMenu>::new("documents-sidebar")
            .collapsible(false)
            .w(SIDEBAR_WIDTH)
            .header(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .child(contents),
            )
    }

    fn editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let document = self.history.document();
        let busy = self.projects.edits_blocked();
        let label = self.target.label(document);
        let hint = match self.target {
            EditTarget::Preamble => "Advanced: trusted LaTeX after the generated packages.",
            EditTarget::Block(id) => match document
                .blocks
                .iter()
                .find(|block| block.id == id)
                .map(|block| block.kind)
            {
                Some(BlockKind::Equation) => {
                    "Enter a LaTeX math expression without display delimiters."
                }
                Some(BlockKind::RawLatex) => {
                    "Advanced: inserted as trusted LaTeX, without escaping."
                }
                _ => "Plain text. Add a paragraph to start a new paragraph in the output.",
            },
            _ => "Plain text. This appears in the document’s title area.",
        };
        let controls = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                Button::new("undo-document")
                    .ghost()
                    .xsmall()
                    .label("Undo")
                    .disabled(busy || !self.history.can_undo())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.history_step(false, window, cx)),
                    ),
            )
            .child(
                Button::new("redo-document")
                    .ghost()
                    .xsmall()
                    .label("Redo")
                    .disabled(busy || !self.history.can_redo())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.history_step(true, window, cx)),
                    ),
            )
            .child(
                Button::new("save-document")
                    .ghost()
                    .xsmall()
                    .label(if self.projects.path.is_some() {
                        "Save"
                    } else {
                        "Save…"
                    })
                    .disabled(busy)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.save_document(false, window, cx)),
                    ),
            );
        div()
            .debug_selector(|| "editor-pane".into())
            .overflow_hidden()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(BACKGROUND))
            .child(pane_bar("Document").child(controls))
            .when_some(self.projects.notice.as_ref(), |pane, notice| {
                pane.child(
                    div()
                        .max_h(px(100.))
                        .flex_shrink_0()
                        .overflow_y_scrollbar()
                        .p_2()
                        .child(
                            Alert::info("project-notice", notice.clone())
                                .title("Project and export"),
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
                    .gap_2()
                    .px_3()
                    .py_3()
                    .child(
                        div()
                            .overflow_hidden()
                            .text_size(px(23.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(short_label(document_title(document))),
                    )
                    .child(self.document_properties(cx))
                    .child(self.block_controls(cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                            .when_some(
                                match self.target {
                                    EditTarget::Block(id) => Some(id),
                                    _ => None,
                                },
                                |bar, id| {
                                    bar.child(
                                        Button::new("remove-block")
                                            .ghost()
                                            .xsmall()
                                            .label("Remove block")
                                            .disabled(busy)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.remove_block(id, window, cx)
                                            })),
                                    )
                                },
                            ),
                    )
                    .child(
                        Textarea::new(&self.draft)
                            .aria_label(label)
                            .disabled(busy)
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .bg(rgb(BACKGROUND))
                            .text_size(px(15.)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED_TEXT))
                            .child(hint),
                    ),
            )
    }

    fn document_properties(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let settings = self.history.document().settings;
        let busy = self.projects.edits_blocked();
        let fields = [
            ("title", "Title", EditTarget::Title),
            ("author", "Author", EditTarget::Author),
            ("preamble", "Preamble", EditTarget::Preamble),
        ];
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .children(fields.map(|(key, label, target)| {
                Button::new(key)
                    .xsmall()
                    .ghost()
                    .label(label)
                    .disabled(busy)
                    .when(self.target == target, |button| button.bg(rgb(ELEVATED)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_target(target, true, window, cx)
                    }))
            }))
            .child(
                Button::new("template")
                    .xsmall()
                    .ghost()
                    .disabled(busy)
                    .label(match settings.template {
                        Template::Article => "Letter",
                        Template::Compact => "Compact",
                    })
                    .tooltip("Switch page template")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.edit(
                            |document| {
                                document.settings.template = match document.settings.template {
                                    Template::Article => Template::Compact,
                                    Template::Compact => Template::Article,
                                }
                            },
                            cx,
                        );
                    })),
            )
            .child(
                Button::new("font-size")
                    .xsmall()
                    .ghost()
                    .disabled(busy)
                    .label(match settings.font_size {
                        FontSize::Pt10 => "10 pt",
                        FontSize::Pt11 => "11 pt",
                        FontSize::Pt12 => "12 pt",
                    })
                    .tooltip("Switch document font size")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.edit(
                            |document| {
                                document.settings.font_size = match document.settings.font_size {
                                    FontSize::Pt10 => FontSize::Pt11,
                                    FontSize::Pt11 => FontSize::Pt12,
                                    FontSize::Pt12 => FontSize::Pt10,
                                }
                            },
                            cx,
                        );
                    })),
            )
    }

    fn block_controls(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let blocks = &self.history.document().blocks;
        let busy = self.projects.edits_blocked();
        let selected = blocks
            .iter()
            .position(|block| self.target == EditTarget::Block(block.id));
        let adjacent = [
            (
                "previous-block",
                "‹",
                "Previous block",
                selected
                    .and_then(|index| index.checked_sub(1))
                    .and_then(|index| blocks.get(index)),
            ),
            (
                "next-block",
                "›",
                "Next block",
                selected.map_or_else(|| blocks.first(), |index| blocks.get(index + 1)),
            ),
        ];
        let add = [
            ("add-paragraph", "+ Text", BlockKind::Paragraph),
            ("add-heading", "+ Heading", BlockKind::Heading),
            ("add-equation", "+ Math", BlockKind::Equation),
            ("add-raw", "+ LaTeX", BlockKind::RawLatex),
        ];
        div()
            .border_y_1()
            .border_color(rgb(BORDER))
            .py_1()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(adjacent.map(|(key, label, help, block)| {
                let block = block.map(|block| block.id);
                Button::new(key)
                    .xsmall()
                    .ghost()
                    .label(label)
                    .tooltip(help)
                    .accessibility_label(help)
                    .disabled(busy || block.is_none())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(id) = block {
                            this.set_target(EditTarget::Block(id), true, window, cx);
                        }
                    }))
            }))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED_TEXT))
                    .child(match selected {
                        Some(index) => format!("{}/{}", index + 1, blocks.len()),
                        None => format!("{} blocks", blocks.len()),
                    }),
            )
            .children(add.map(|(key, title, kind)| {
                Button::new(key)
                    .xsmall()
                    .ghost()
                    .label(title)
                    .disabled(busy)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.add_block(kind, window, cx)),
                    )
            }))
    }

    fn preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.flight.borrow().is_some();
        let body = match &self.frame {
            Some(frame) => self.pages(frame, cx).into_any_element(),
            None if running => preview_notice("Building preview…", "rtex is starting LuaLaTeX. You can keep editing.").into_any_element(),
            None => preview_notice("Live preview is paused", "Start it to typeset this document and follow your edits. Only typeset LaTeX you trust.").into_any_element(),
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
                                    .disabled(self.projects.edits_blocked() || self.trust_pending)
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
                                        .child(self.editor(cx)),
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
                    .child(self.projects.status(self.history.document()))
                    .child(self.preview_status()),
            )
    }
}

fn block_label(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Paragraph => "Paragraph",
        BlockKind::Heading => "Heading",
        BlockKind::Equation => "Display equation",
        BlockKind::RawLatex => "Raw LaTeX",
    }
}

fn document_title(document: &Document) -> &str {
    if document.title.trim().is_empty() {
        "Untitled"
    } else {
        &document.title
    }
}

fn short_label(label: &str) -> String {
    let normalized = label.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = normalized.chars();
    let mut label: String = chars.by_ref().take(24).collect();
    if let Some(last) = chars.next() {
        label.push(if chars.next().is_some() { '…' } else { last });
    }
    label
}

fn sidebar_label(label: &'static str) -> gpui_kit::Div {
    div()
        .px_2()
        .pt_2()
        .text_size(px(11.))
        .text_color(rgb(MUTED_TEXT))
        .child(label)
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
