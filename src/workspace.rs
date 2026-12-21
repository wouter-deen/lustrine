use std::{cell::RefCell, rc::Rc, sync::Arc, thread};

use tokio::sync::{mpsc, oneshot, watch};

mod assets;
mod citation_picker;
mod document_settings;
mod latex_catalog;
mod latex_completion;
mod latex_symbols;
mod launcher;
mod menus;
mod outline_search;
mod package_backend;
mod packages;
mod projects;
mod reference_forms;
mod references;
mod sections;
mod sidebar;
mod writing_ui;
use document_settings::SettingsPanel;
use latex_catalog::InstalledCatalog;
use launcher::Screen;
use menus::Menu;
use projects::Projects;
use sections::SectionTree;
use sidebar::{COMPACT_SIDEBAR_WIDTH, WorkspacePage};

use writing_ui::WritingState;

use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, PromptLevel, Render, ScrollStrategy, Styled as _,
    Subscription, WeakEntity, Window, actions,
    assets::IconName,
    base::ResizeHandleState,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, TitleBar,
        VirtualListScrollHandle,
        alert::Alert,
        button::{Button, ButtonVariants as _},
        input::{InputEvent, TextareaState},
        menu::PopupMenuItem,
        resizable::{ResizableState, h_resizable, resizable_panel},
        scroll::{ScrollableElement as _, ScrollbarAxis},
        spinner::Spinner,
        status_bar::StatusBar,
        tag::Tag,
        v_virtual_list,
    },
    div, img,
    prelude::FluentBuilder as _,
    px, rgb, size,
};

use crate::{
    document::{Document, History},
    engine::{LocateQuery, Located, Source},
    latex_project::Bundle,
    preview::{self, Drawing, Frame, PreparedPage, Timing, Update},
    preview_cache::Cache as DiskCache,
};

actions!(lustrine, [InsertCitation]);

const DEFAULT_SIDEBAR_WIDTH: Pixels = px(272.);
const MIN_SIDEBAR_WIDTH: Pixels = px(204.);
const MIN_EDITOR_WIDTH: Pixels = px(340.);
const MIN_PREVIEW_WIDTH: Pixels = px(280.);

const ZOOM: [f32; 7] = [0.50, 0.65, 0.75, 1.0, 1.25, 1.50, 2.0];
const DEFAULT_ZOOM: usize = 1;
const PAGE_GAP: Pixels = px(24.);
const WORKSPACE_RADIUS: Pixels = px(20.);

pub(crate) struct Workspace {
    history: History,
    projects: Projects,
    launcher_history: launcher::LauncherHistory,
    screen: Screen,
    target: EditTarget,
    metadata: Option<(Entity<TextareaState>, Subscription)>,
    writing: WritingState,
    sections: SectionTree,
    packages: packages::Packages,
    references: references::References,
    assets: assets::Assets,
    settings_panel: SettingsPanel,
    trusted: bool,
    trust_pending: bool,
    sidebar_open: bool,
    active_page: WorkspacePage,
    editor_split: Entity<ResizableState>,
    frame: Option<Frame>,
    /// Whether the live session has delivered a frame; cached frames yield to it.
    live_frame: bool,
    message: Option<String>,
    source_revision: u64,
    session: u64,
    zoom: usize,
    scroll: VirtualListScrollHandle,
    locate_request: u64,
    pending_locate: Option<PendingLocate>,
    flight: Rc<RefCell<Option<Compilation>>>,
    stopping: Rc<RefCell<Vec<oneshot::Receiver<()>>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditTarget {
    Body,

    Author,
    Preamble,
}

impl EditTarget {
    fn label(self) -> &'static str {
        match self {
            Self::Author => "Author",
            Self::Preamble => "Custom preamble (LaTeX)",
            Self::Body => "Document body",
        }
    }

    fn text_mut(self, document: &mut Document) -> Option<&mut String> {
        match self {
            Self::Author => Some(&mut document.author),
            Self::Preamble => Some(&mut document.preamble),
            Self::Body => None,
        }
    }

    fn text(self, document: &Document) -> &str {
        match self {
            Self::Author => &document.author,
            Self::Preamble => &document.preamble,
            Self::Body => "",
        }
    }
}

struct Compilation {
    awaiting_frame: bool,
    source: watch::Sender<Source>,
    locate: mpsc::Sender<LocateQuery>,
    done: oneshot::Receiver<()>,
    bundle: Option<Arc<Bundle>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LocatePurpose {
    /// Double-click: jump to the source word in the editor.
    ReverseSearch,
    /// Single click on a colored glyph: follow the link (citation or URL).
    FollowLink,
    /// Forward query after a `\ref` click: scroll the preview to the label's page.
    FollowRef,
}

struct PendingLocate {
    id: u64,
    revision: u64,
    word: Option<String>,
    progress: f32,
    purpose: LocatePurpose,
}

/// A double-clicked preview row, with the word under the cursor and its page.
struct PreviewHit {
    page: usize,
    unit: i64,
    row: i32,
    word: Option<String>,
    x: f32,
}

impl Workspace {
    pub(crate) fn bind_native_menus(cx: &mut gpui_kit::App) {
        menus::init(cx);
    }

    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(
            Projects::new(),
            InstalledCatalog::system(),
            Screen::Launcher,
            window,
            cx,
        )
    }

    #[cfg(test)]
    fn with_projects(
        projects: Projects,
        installed: InstalledCatalog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(projects, installed, Screen::Editing, window, cx)
    }

    fn build(
        projects: Projects,
        installed: InstalledCatalog,
        screen: Screen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editing = screen == Screen::Editing;
        let document = if editing {
            Document::example()
        } else {
            Document::new()
        };
        let mut writing = WritingState::new(&document, installed, window, cx);
        if editing {
            writing.refresh_completions(cx);
        }
        let sections = SectionTree::new(&document, window, cx);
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
            settings_panel: SettingsPanel::new(document.settings, window, cx),
            history: History::new(document),
            projects,
            launcher_history: launcher::LauncherHistory::default(),
            screen,
            target: EditTarget::Body,
            metadata: None,
            writing,
            sections,
            packages: packages::Packages::new(window, cx),
            references: references::References::new(window, cx),
            assets: assets::Assets::new(window, cx),
            trusted: editing,
            trust_pending: false,
            sidebar_open: true,
            active_page: WorkspacePage::Editor,
            editor_split: cx.new(|_| ResizableState::default()),
            frame: None,
            live_frame: false,
            message: None,
            source_revision: 0,
            session: 0,
            zoom: DEFAULT_ZOOM,
            scroll: VirtualListScrollHandle::new(),
            locate_request: 0,
            pending_locate: None,
            flight,
            stopping,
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
                if !matches!(event, InputEvent::Change)
                    || !this
                        .metadata
                        .as_ref()
                        .is_some_and(|(active, _)| active == draft)
                {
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
        if self.target != target {
            self.writing.reset_context();
        }
        self.target = target;
        if target == EditTarget::Body {
            self.metadata = None;
        } else {
            self.metadata = Some(Self::field(
                target.text(self.history.document()),
                window,
                cx,
            ));
        }
        if focus {
            if let Some((field, _)) = &self.metadata {
                field.update(cx, |draft, cx| draft.focus(window, cx));
            } else {
                self.focus_body(window, cx);
            }
        }
        cx.notify();
    }

    fn edit(&mut self, change: impl FnOnce(&mut Document), cx: &mut Context<Self>) -> bool {
        self.commit_edit(change, self.bookmark(cx), false, cx)
    }

    fn document_changed(&mut self, cx: &mut Context<Self>) {
        self.sections.sync(self.history.document(), cx);
        self.writing.refresh_completions(cx);
        self.source_revision += 1;
        self.message = None;
        if self.active_page == WorkspacePage::References {
            self.sync_references();
        }
        if let Some(flight) = self.flight.borrow().as_ref()
            && Bundle::same_snapshot(&flight.bundle, &self.history.document().latex_project)
        {
            flight.source.send_replace(self.source());
        }
        self.autosave_document(cx);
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
        self.live_frame = false;
        self.message = None;
        self.trusted = false;
        self.trust_pending = false;
        self.settings_panel = SettingsPanel::new(document.settings, window, cx);
        self.active_page = WorkspacePage::Editor;
        self.history = History::new(document);
        self.references = references::References::new(window, cx);
        self.assets = assets::Assets::new(window, cx);
        self.package_document_replaced(cx);
        self.sections = SectionTree::new(self.history.document(), window, cx);
        self.writing = WritingState::new(
            self.history.document(),
            self.writing.installed_catalog(),
            window,
            cx,
        );
        self.writing.refresh_completions(cx);
        self.set_target(EditTarget::Body, false, window, cx);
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

    fn recheck_preview_bundle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.flight.borrow().as_ref().is_some_and(|flight| {
            !Bundle::same_snapshot(&flight.bundle, &self.history.document().latex_project)
        });
        if changed && self.stop_worker() {
            self.start_live_preview(window, cx);
        }
    }

    fn toggle_live(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.edits_blocked() || self.trust_pending {
            return;
        }
        if self.stop_worker() {
            self.session += 1;
            self.message = None;
            cx.notify();
        } else {
            self.request_live_preview(window, cx);
        }
    }

    fn request_live_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.edits_blocked() || self.trust_pending || self.flight.borrow().is_some() {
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
                        this.start_live_preview(window, cx);
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        self.start_live_preview(window, cx);
    }

    fn start_live_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session += 1;
        self.message = None;
        self.live_frame = false;
        let session = self.session;
        let (source, input) = watch::channel(self.source());
        let (locate, locate_rx) = mpsc::channel(4);
        let bundle = self.history.document().latex_project.clone();
        let staged = bundle.clone();
        let disk = self
            .projects
            .data_root()
            .ok()
            .map(|root| DiskCache::new(root.join("preview-cache")));
        let (complete, done) = oneshot::channel();
        let (output, mut rx) = mpsc::channel(8);
        let started = thread::Builder::new()
            .name("lustrine-typeset".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("Cannot start the typesetting worker: {e}"))
                    .and_then(|runtime| {
                        runtime.block_on(preview::run_project(
                            input,
                            output.clone(),
                            Some(locate_rx),
                            staged.as_deref(),
                            disk.as_ref(),
                        ))
                    });
                let _ = output.blocking_send(Update::Stopped(result));
                let _ = complete.send(());
            });
        match started {
            Ok(_) => {
                self.flight.replace(Some(Compilation {
                    awaiting_frame: true,
                    source,
                    locate,
                    done,
                    bundle,
                }));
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
        match update {
            Update::Located { id, result } => self.receive_located(id, result, window, cx),
            update => self.receive(update, window),
        }
        cx.notify();
        true
    }

    /// Applies a locate answer while the document is unchanged since the query.
    fn receive_located(
        &mut self,
        id: u64,
        result: Located,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matches = self
            .pending_locate
            .as_ref()
            .is_some_and(|pending| pending.id == id && pending.revision == self.source_revision);
        if !matches {
            return;
        }
        let pending = self.pending_locate.take().expect("checked above");
        match (pending.purpose, result) {
            (LocatePurpose::ReverseSearch, Located::Source(range)) => {
                self.jump_to_located(range, pending.word.as_deref(), pending.progress, window, cx);
            }
            (LocatePurpose::FollowLink, Located::Source(range)) => {
                self.follow_link_target(range, pending.progress, window, cx);
            }
            (LocatePurpose::FollowRef, Located::Unit(unit)) => {
                self.scroll_to_unit(unit, cx);
            }
            (LocatePurpose::FollowRef, Located::Unmapped) => {
                self.message = Some("The referenced label is not in the current preview.".into());
                cx.notify();
            }
            _ => {}
        }
    }

    /// Scrolls the preview to the page containing `unit`.
    fn scroll_to_unit(&mut self, unit: i64, cx: &mut Context<Self>) {
        let Some(frame) = &self.frame else {
            return;
        };
        for (index, page) in frame.pages.iter().enumerate() {
            if let Drawing::Native(native) = &page.drawing
                && native.contains_unit(unit)
            {
                self.scroll.scroll_to_item(index, ScrollStrategy::Center);
                cx.notify();
                return;
            }
        }
        self.message = Some("The referenced label's page is not in the current preview.".into());
        cx.notify();
    }

    /// Follows a captured link annotation's target directly: URIs open in the
    /// system browser, named destinations scroll the preview to the page
    /// containing the matching `pdf_dest`.
    fn follow_link_annotation(
        &mut self,
        target: crate::render::LinkTarget,
        cx: &mut Context<Self>,
    ) {
        match target {
            crate::render::LinkTarget::Uri(url) => {
                cx.open_url(&url);
            }
            crate::render::LinkTarget::Dest(name) => {
                self.scroll_to_destination(&name, cx);
            }
        }
    }

    /// Scrolls the preview to the page containing the named destination.
    /// Destinations are collected from every native page in the current frame.
    fn scroll_to_destination(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(frame) = &self.frame else {
            return;
        };
        for (index, page) in frame.pages.iter().enumerate() {
            if let Drawing::Native(native) = &page.drawing
                && native.destinations().iter().any(|dest| dest.name == name)
            {
                self.scroll.scroll_to_item(index, ScrollStrategy::Center);
                cx.notify();
                return;
            }
        }
        self.message = Some(format!("Destination {name} is not in the current preview."));
        cx.notify();
    }

    /// Fallback link handling when no captured link annotation was hit: parses
    /// the located source span for a link command. URLs open in the system
    /// browser and cross-references scroll the preview to the label. Citations
    /// without captured annotations cannot be scrolled to their bibliography
    /// entry (biblatex generates those without source spans), so they show a
    /// notice instead of opening the References panel.
    fn follow_link_target(
        &mut self,
        range: std::ops::Range<usize>,
        progress: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let document = self.history.document();
        let generated = document.generate();
        let Some(target) = crate::preview_link::parse_link_at(&generated.source, range, progress)
        else {
            return;
        };
        match target {
            crate::preview_link::LinkTarget::Citation(key) => {
                self.message = Some(format!(
                    "Citation {key} has no captured link target in this preview."
                ));
                cx.notify();
            }
            crate::preview_link::LinkTarget::Url(url) => {
                cx.open_url(&url);
            }
            crate::preview_link::LinkTarget::Ref(label) => {
                self.follow_ref_link(&generated.source, &label);
            }
        }
        let _ = window;
    }

    /// Sends a forward locate query for a `\ref` target: find the `\label` in
    /// the generated source, then ask the engine which capture unit contains
    /// it so the preview can scroll to that unit's page.
    fn follow_ref_link(&mut self, source: &str, label: &str) {
        if self.projects.edits_blocked() {
            return;
        }
        let Some(offset) = crate::preview_link::find_label(source, label) else {
            self.message = Some(format!("No \\label{{{label}}} found in the document."));
            return;
        };
        self.locate_request += 1;
        let id = self.locate_request;
        let sent = self.flight.borrow().as_ref().is_some_and(|flight| {
            flight
                .locate
                .try_send(LocateQuery::Forward { id, offset })
                .is_ok()
        });
        if sent {
            self.pending_locate = Some(PendingLocate {
                id,
                revision: self.source_revision,
                word: None,
                progress: 0.,
                purpose: LocatePurpose::FollowRef,
            });
        }
    }

    /// Queries the engine for the source of a double-clicked preview row.
    fn locate_preview_unit(&mut self, hit: PreviewHit) {
        self.query_preview_unit(hit, LocatePurpose::ReverseSearch);
    }

    /// Queries the engine for the source of a single-clicked preview link.
    fn follow_preview_link(&mut self, hit: PreviewHit) {
        self.query_preview_unit(hit, LocatePurpose::FollowLink);
    }

    fn query_preview_unit(&mut self, hit: PreviewHit, purpose: LocatePurpose) {
        if self.projects.edits_blocked() {
            return;
        }
        let progress = self.locate_progress(&hit);
        self.locate_request += 1;
        let id = self.locate_request;
        let sent = self.flight.borrow().as_ref().is_some_and(|flight| {
            flight
                .locate
                .try_send(LocateQuery::Reverse { id, unit: hit.unit })
                .is_ok()
        });
        if sent {
            self.pending_locate = Some(PendingLocate {
                id,
                revision: self.source_revision,
                word: hit.word,
                progress,
                purpose,
            });
        }
    }

    /// The click's progress through the unit's typeset rows, for choosing among
    /// repeated words in the source span.
    fn locate_progress(&self, hit: &PreviewHit) -> f32 {
        let Some(frame) = &self.frame else {
            return 0.;
        };
        let mut before = 0f32;
        let mut total = 0f32;
        let mut found = false;
        for (index, page) in frame.pages.iter().enumerate() {
            let Drawing::Native(page) = &page.drawing else {
                continue;
            };
            for (row, x, w) in page.unit_row_geometries(hit.unit) {
                total += w;
                if found {
                    continue;
                }
                if index == hit.page && row == hit.row {
                    before += (hit.x - x).clamp(0., w);
                    found = true;
                } else {
                    before += w;
                }
            }
        }
        if found && total > 0. {
            (before / total).clamp(0., 1.)
        } else {
            0.
        }
    }

    fn receive(&mut self, update: Update, window: &mut Window) {
        match update {
            Update::Frame(frame) => {
                self.live_frame = true;
                self.apply_frame(frame, window);
            }
            Update::CachedFrame(frame) => {
                // Cached pages are a stopgap: never replace a live frame, and only
                // show while the document is unchanged since the session started.
                if !self.live_frame && frame.revision == self.source_revision {
                    self.apply_frame(frame, window);
                }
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

    fn apply_frame(&mut self, frame: Frame, window: &mut Window) {
        if self
            .frame
            .as_ref()
            .is_some_and(|shown| shown.revision > frame.revision)
        {
            return;
        }
        if frame.revision == self.source_revision {
            self.message = None;
            if let Some(flight) = self.flight.borrow_mut().as_mut() {
                flight.awaiting_frame = false;
            }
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

    fn project_notice(&self) -> Option<impl IntoElement> {
        self.projects.notice.as_ref().map(|message| {
            div()
                .max_h(px(100.))
                .flex_shrink_0()
                .px_4()
                .py_2()
                .child(Alert::info("project-notice", message.clone()).title("Project and export"))
        })
    }

    fn focus_editor_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((field, _)) = &self.metadata {
            field.update(cx, |draft, cx| draft.focus(window, cx));
        } else {
            self.focus_body(window, cx);
        }
    }

    fn show_document_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.projects.edits_blocked() && self.history.document().imported_latex().is_none() {
            self.active_page = WorkspacePage::Editor;
            self.set_target(EditTarget::Author, true, window, cx);
        }
    }

    fn editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.projects.edits_blocked();
        let details = self.target != EditTarget::Body;
        let controls = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                Button::new("undo-document")
                    .ghost()
                    .icon(IconName::Undo2)
                    .rounded(cx.theme().radius_full())
                    .accessibility_label("Undo document edit")
                    .tooltip("Undo document edit")
                    .disabled(busy || !self.history.can_undo())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.history_step(false, window, cx)),
                    ),
            )
            .child(
                Button::new("redo-document")
                    .ghost()
                    .icon(IconName::Redo2)
                    .rounded(cx.theme().radius_full())
                    .accessibility_label("Redo document edit")
                    .tooltip("Redo document edit")
                    .disabled(busy || !self.history.can_redo())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.history_step(true, window, cx)),
                    ),
            )
            .when(!details, |controls| {
                controls
                    .child(div().mx_1().h_4().w(px(1.)).bg(cx.theme().border))
                    .child(
                        Button::new("section-cite")
                            .debug_selector(|| "section-cite".into())
                            .ghost()
                            .icon(IconName::Quote)
                            .label("Insert citation…")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_citation_picker(window, cx);
                            })),
                    )
            });
        div()
            .debug_selector(|| "editor-pane".into())
            .overflow_hidden()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                if details {
                    pane_bar(IconName::FileText, "Document details", cx)
                } else {
                    pane_bar(IconName::Code, "Source", cx)
                }
                .child(controls),
            )
            .child(self.writing_surface(cx))
    }

    fn metadata_controls(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let busy = self.projects.edits_blocked();
        let fields = [
            ("author", "Author", EditTarget::Author),
            ("preamble", "Custom preamble", EditTarget::Preamble),
        ];
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .children(fields.map(|(key, label, target)| {
                Button::new(key)
                    .ghost()
                    .label(label)
                    .disabled(busy)
                    .selected(self.target == target)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_target(target, true, window, cx)
                    }))
            }))
    }

    fn preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.flight.borrow().is_some();
        let body = match &self.frame {
            Some(frame) => self.pages(frame, cx).into_any_element(),
            None if self.preview_is_compiling() => preview_notice(
                "Building preview…",
                "You can keep editing while the first page is typeset.",
                cx,
            )
            .into_any_element(),
            None if self.message.is_some() => preview_notice(
                "No rendered preview yet",
                "Check the typesetting status above.",
                cx,
            )
            .when(!running, |notice| {
                notice.child(self.typeset_button(false, cx))
            })
            .into_any_element(),
            None => preview_notice(
                "Live preview is off",
                "Typeset the whole document as you write. Only preview LaTeX you trust.",
                cx,
            )
            .child(self.typeset_button(false, cx))
            .into_any_element(),
        };
        let workspace = cx.weak_entity();
        let has_pages = self.frame.is_some();
        let zoom = self.zoom;
        let can_toggle = !self.projects.edits_blocked() && !self.trust_pending;
        let can_export = !self.projects.file_action_pending();
        let pane = div()
            .id("preview-context")
            .debug_selector(|| "preview-pane".into())
            .overflow_hidden()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(
                pane_bar(IconName::Eye, "Preview", cx).child(
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .when(self.frame.is_some(), |bar| {
                            bar.child(self.zoom_controls(cx))
                        })
                        .when(running || self.frame.is_some(), |bar| {
                            bar.child(self.typeset_button(running, cx))
                        }),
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
                    .bg(cx.theme().muted)
                    .child(body),
            )
            .child(self.preview_footer(cx));
        menus::context_menu(pane, move |_, _| {
            let mut menu = Menu::new().item(workspace_menu_item(
                &workspace,
                if running {
                    "Pause live preview"
                } else {
                    "Start live preview"
                },
                if running {
                    IconName::Pause
                } else {
                    IconName::Play
                },
                !can_toggle,
                |view, window, cx| view.toggle_live(window, cx),
            ));
            if has_pages {
                menu = menu.separator().item(workspace_menu_item(
                    &workspace,
                    "Reset zoom",
                    IconName::ZoomIn,
                    zoom == DEFAULT_ZOOM,
                    |view, _, cx| view.zoom_to(DEFAULT_ZOOM, cx),
                ));
            }
            menu.separator().item(workspace_menu_item(
                &workspace,
                "Export PDF…",
                IconName::FileOutput,
                !can_export,
                |view, window, cx| view.export_document(true, window, cx),
            ))
        })
    }

    fn typeset_button(&self, running: bool, cx: &mut Context<Self>) -> impl IntoElement {
        div().debug_selector(|| "typeset-control".into()).child(
            Button::new("typeset")
                .disabled(self.projects.edits_blocked() || self.trust_pending)
                .when(running, |button| {
                    button.ghost().icon(IconName::Pause).label("Pause")
                })
                .when(!running, |button| {
                    button.primary().icon(IconName::Play).label("Start live")
                })
                .tooltip("Only typeset LaTeX you trust. LuaLaTeX is not sandboxed.")
                .on_click(cx.listener(|this, _, window, cx| this.toggle_live(window, cx))),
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
                    .small()
                    .icon(IconName::Minus)
                    .rounded(cx.theme().radius_full())
                    .accessibility_label("Zoom out")
                    .disabled(self.zoom == 0)
                    .on_click(cx.listener(move |this, _, _, cx| this.zoom_to(down, cx))),
            )
            .child(
                Button::new("reset-zoom")
                    .ghost()
                    .small()
                    .label(format!("{:.0}%", ZOOM[self.zoom] * 100.0))
                    .tooltip("Reset preview zoom")
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_to(DEFAULT_ZOOM, cx))),
            )
            .child(
                Button::new("zoom-in")
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .rounded(cx.theme().radius_full())
                    .accessibility_label("Zoom in")
                    .disabled(up == ZOOM.len())
                    .on_click(cx.listener(move |this, _, _, cx| this.zoom_to(up, cx))),
            )
    }

    fn pages(&self, frame: &Frame, cx: &Context<Self>) -> impl IntoElement {
        let pages = frame.pages.clone();
        let revision = self.source_revision;
        let scale = ZOOM[self.zoom];
        let workspace = cx.weak_entity();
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
                                preview_page(
                                    index,
                                    &pages[index],
                                    row_width,
                                    scale,
                                    revision,
                                    workspace.clone(),
                                )
                            })
                            .collect()
                    },
                )
                .track_scroll(&self.scroll),
            )
            .scrollbar(&self.scroll, ScrollbarAxis::Both)
    }

    fn preview_is_compiling(&self) -> bool {
        self.message.is_none()
            && self.flight.borrow().as_ref().is_some_and(|flight| {
                flight.awaiting_frame
                    || self.frame.as_ref().is_none_or(|frame| {
                        frame.revision != self.source_revision
                            || matches!(
                                frame.timing,
                                Timing::Layout {
                                    converged: false,
                                    ..
                                } | Timing::Paragraph {
                                    provisional: true,
                                    ..
                                }
                            )
                    })
            })
    }

    fn preview_status(&self) -> String {
        if self.preview_is_compiling() {
            return "Compiling…".into();
        }
        match &self.frame {
            None if self.message.is_some() => "Preview unavailable".into(),
            None => "Preview off".into(),
            Some(_) if self.flight.borrow().is_none() => "Paused".into(),
            Some(frame) if frame.revision != self.source_revision => "Last rendered preview".into(),
            Some(frame) if frame.pages.len() == 1 => "1 page".into(),
            Some(frame) => format!("{} pages", frame.pages.len()),
        }
    }

    fn preview_footer(&self, cx: &Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "preview-footer".into())
            .flex_shrink_0()
            .child(
                StatusBar::new()
                    .bg(cx.theme().background)
                    .left(
                        div()
                            .min_w_0()
                            .text_ellipsis()
                            .child(self.projects.status(self.history.document())),
                    )
                    .right(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_1p5()
                            .when(self.preview_is_compiling(), |status| {
                                let indicator = div()
                                    .id("preview-compiling")
                                    .debug_selector(|| "preview-compiling".into());
                                let color = cx.theme().muted_foreground;
                                status.child(if cx.reduce_motion() {
                                    indicator.child(
                                        Icon::new(IconName::Loader).xsmall().text_color(color),
                                    )
                                } else {
                                    indicator.child(Spinner::new().xsmall().color(color))
                                })
                            })
                            .child(self.preview_status()),
                    ),
            )
    }
}

impl Workspace {
    fn editing_surface(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let writing_min = MIN_EDITOR_WIDTH + MIN_PREVIEW_WIDTH;
        let max_sidebar = (window.viewport_size().width - writing_min).max(MIN_SIDEBAR_WIDTH);
        let compact_width = if self.sidebar_open {
            px(0.)
        } else {
            COMPACT_SIDEBAR_WIDTH
        };
        h_resizable("workspace-split")
            // The workspace card owns the seam, not the rectangular resize handle.
            .with_handle_appearance(Rc::new(|handle, _, cx| {
                Some(
                    div()
                        .w(px(1.))
                        .h_full()
                        .flex()
                        .items_center()
                        .when(handle.state() != ResizeHandleState::Idle, |handle| {
                            handle.child(
                                div()
                                    .flex_shrink_0()
                                    .ml(px(-1.))
                                    .w(px(3.))
                                    .h(px(26.))
                                    .rounded_full()
                                    .bg(cx.theme().muted_foreground.opacity(0.55)),
                            )
                        })
                        .into_any_element(),
                )
            }))
            .child(
                resizable_panel()
                    .size(DEFAULT_SIDEBAR_WIDTH)
                    .size_range(MIN_SIDEBAR_WIDTH..max_sidebar)
                    .fixed()
                    .visible(self.sidebar_open)
                    .child(self.sidebar(false, cx)),
            )
            .child(
                resizable_panel()
                    .size_range((writing_min + compact_width)..Pixels::MAX)
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .when(!self.sidebar_open, |pane| {
                                pane.child(self.sidebar(true, cx))
                            })
                            .child(self.writing_area(cx)),
                    ),
            )
    }

    fn writing_area(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let surface = div()
            .debug_selector(|| "writing-surface".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .rounded_l(WORKSPACE_RADIUS)
            .overflow_hidden()
            .bg(cx.theme().background)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_l(WORKSPACE_RADIUS)
                    .border_l_1()
                    .border_color(cx.theme().border),
            )
            .children(self.project_notice())
            .child(div().flex_1().min_h_0().child(self.workspace_page(cx)))
            .children(self.package_warning(cx));
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(
                // The card's corner cutouts reveal the same native material as the sidebar.
                div()
                    .debug_selector(|| "writing-corner-backing".into())
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(WORKSPACE_RADIUS)
                    .bg(sidebar::sidebar_background(cx)),
            )
            .child(surface)
    }

    fn workspace_page(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (title, description, body) = match self.active_page {
            WorkspacePage::Editor => {
                return h_resizable("writing-split")
                    .with_state(&self.editor_split)
                    .child(
                        resizable_panel()
                            .size(px(448.))
                            .size_range(MIN_EDITOR_WIDTH..Pixels::MAX)
                            .child(self.editor(cx)),
                    )
                    .child(
                        resizable_panel()
                            .size_range(MIN_PREVIEW_WIDTH..Pixels::MAX)
                            .child(self.preview(cx)),
                    )
                    .into_any_element();
            }
            WorkspacePage::References => (
                "References",
                "Collect sources and manage the bibliography for this document.",
                self.reference_manager(cx).into_any_element(),
            ),
            WorkspacePage::Assets => (
                "Assets",
                "Manage the files bundled with this project.",
                self.assets_panel(cx).into_any_element(),
            ),
            WorkspacePage::Settings => (
                "Document Settings",
                "Adjust the layout and typography of the typeset document.",
                if self.history.document().imported_latex().is_some() {
                    div().debug_selector(|| "imported-layout-notice".into())
                        .p_5().rounded_xl().border_1().border_color(cx.theme().border)
                        .flex().flex_col().gap_3()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Layout is managed in LaTeX"))
                        .child(div().text_sm().text_color(cx.theme().muted_foreground)
                            .child("This imported project keeps its original layout. Change its settings in the entry file."))
                        .child(Button::new("settings-open-source")
                            .debug_selector(|| "settings-open-source".into()).outline().self_start()
                            .icon(IconName::Code).label("Open source")
                            .on_click(cx.listener(|view, _, window, cx| view.jump_to_section(None, window, cx))))
                        .into_any_element()
                } else {
                    self.document_settings(cx).into_any_element()
                },
            ),
            WorkspacePage::Packages => (
                "Packages",
                "Manage document packages and browse the TeX Live catalog.",
                self.packages_panel(cx).into_any_element(),
            ),
        };
        div()
            .debug_selector(|| "management-page".into())
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .px_8()
            .pt_8()
            .pb_4()
            .child(
                div()
                    .w_full()
                    .max_w(px(1120.))
                    .min_h_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_shrink_0()
                            .pb_5()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(29.))
                                    .line_height(px(36.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(description),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .child(body),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .text_color(cx.theme().foreground);
        if self.screen == Screen::Editing {
            shell.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.editing_surface(window, cx)),
            )
        } else {
            shell
                .bg(cx.theme().background)
                .child(
                    TitleBar::new()
                        .bg(gpui_kit::transparent_black())
                        .border_b_0(),
                )
                .children(self.project_notice())
                .child(self.launcher(cx))
        }
    }
}

fn workspace_menu_item(
    workspace: &WeakEntity<Workspace>,
    label: &'static str,
    icon: IconName,
    disabled: bool,
    operation: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) -> PopupMenuItem {
    let workspace = workspace.clone();
    PopupMenuItem::new(label)
        .icon(icon)
        .disabled(disabled)
        .on_click(move |_, window, cx| {
            let _ = workspace.update(cx, |view, cx| operation(view, window, cx));
        })
}

fn project_menu(workspace: &WeakEntity<Workspace>, cx: &gpui_kit::App) -> Menu {
    let mut menu = Menu::new();
    let Some(entity) = workspace.upgrade() else {
        return menu;
    };
    let view = entity.read(cx);
    let busy = view.projects.file_action_pending() || view.trust_pending;
    menu = menu
        .item(workspace_menu_item(
            workspace,
            "Browse projects…",
            IconName::FolderOpen,
            busy,
            Workspace::browse_projects,
        ))
        .separator();
    if view.history.document().imported_latex().is_none() {
        menu = menu
            .item(workspace_menu_item(
                workspace,
                "Rename document…",
                IconName::Pencil,
                busy,
                |view, window, cx| view.rename_section(None, window, cx),
            ))
            .item(workspace_menu_item(
                workspace,
                "Document details…",
                IconName::FileText,
                busy,
                Workspace::show_document_details,
            ))
            .separator();
    }
    menu = menu
        .item(workspace_menu_item(
            workspace,
            "Save",
            IconName::Save,
            busy,
            |view, window, cx| view.save_document(false, window, cx),
        ))
        .item(workspace_menu_item(
            workspace,
            "Save as…",
            IconName::Save,
            busy,
            |view, window, cx| view.save_document(true, window, cx),
        ))
        .separator()
        .item(workspace_menu_item(
            workspace,
            "Export LaTeX…",
            IconName::Code,
            busy,
            |view, window, cx| view.export_document(false, window, cx),
        ))
        .item(workspace_menu_item(
            workspace,
            "Export PDF…",
            IconName::FileOutput,
            busy,
            |view, window, cx| view.export_document(true, window, cx),
        ));
    if let Some(path) = view.projects.path.as_ref() {
        let path = path.to_string_lossy().into_owned();
        menu = menu.item(
            PopupMenuItem::new("Copy project path")
                .icon(IconName::Copy)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                }),
        );
    }
    menu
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
    workspace: WeakEntity<Workspace>,
) -> gpui_kit::Div {
    let (width, height) = (px(page.size.0 * scale), px(page.size.1 * scale));
    let content = match &page.drawing {
        Drawing::Native(page) => {
            let workspace = workspace.clone();
            let link_workspace = workspace.clone();
            let link_page = page.clone();
            page.at_scale_locatable(
                scale,
                move |hit, point, _, cx| {
                    let _ = workspace.update(cx, |view, _| {
                        view.locate_preview_unit(PreviewHit {
                            page: index,
                            unit: hit.unit,
                            row: hit.row,
                            word: hit.word,
                            x: f32::from(point.x),
                        });
                    });
                },
                move |hit, point, _window, cx| {
                    // Captured link annotations carry the actual target; use
                    // them directly without a locate round-trip.
                    if let Some(annotation) = link_page.link_annot_at(point) {
                        let target = annotation.target.clone();
                        let _ = link_workspace.update(cx, |view, cx| {
                            view.follow_link_annotation(target, cx);
                        });
                        return;
                    }
                    // Fall back to color-heuristic detection + source parsing.
                    let _ = link_workspace.update(cx, |view, _| {
                        view.follow_preview_link(PreviewHit {
                            page: index,
                            unit: hit.unit,
                            row: hit.row,
                            word: hit.word,
                            x: f32::from(point.x),
                        });
                    });
                },
            )
            .into_any_element()
        }
        Drawing::Pdf { image, revision } => div()
            .size_full()
            .bg(rgb(0xffffff))
            .child(img(image.clone()).size_full())
            .child(
                div()
                    .absolute()
                    .bottom_2()
                    .right_2()
                    .child(Tag::secondary().child(if *revision == source_revision {
                        "PDF fallback"
                    } else {
                        "Older PDF preview"
                    })),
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
                .shadow_sm()
                .debug_selector(move || format!("preview-page-{index}"))
                .child(content),
        )
}

fn preview_notice(
    title: &'static str,
    description: &'static str,
    cx: &Context<Workspace>,
) -> gpui_kit::Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .text_center()
        .gap_3()
        .px_5()
        .child(launcher::icon_tile(IconName::FileText, cx))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .max_w(px(280.))
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(description),
        )
}

fn pane_bar(icon: IconName, label: &'static str, cx: &gpui_kit::App) -> gpui_kit::Div {
    div()
        .h_12()
        .flex_shrink_0()
        .flex()
        .justify_between()
        .items_center()
        .gap_2()
        .px_3()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(icon)
                        .small()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(label),
                ),
        )
}

#[cfg(all(test, debug_assertions))]
mod tests;
