use std::{
    cell::{Cell, RefCell},
    fs,
    path::{self, Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::Duration,
};

use gpui_kit::{Context, PathPromptOptions, PromptLevel, Task, Window};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{Workspace, launcher::Screen};
use crate::{
    document::Document,
    export, latex_project,
    storage::{self, Recent, Recovery, RecoveryStore, Store},
};

const AUTOSAVE_DELAY: Duration = Duration::from_millis(300);
const PROJECT_EXTENSION: &str = "lus";

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileAction {
    Idle,
    Blocking,
    Save { revision: Option<u64> },
}

pub(super) struct Projects {
    pub(super) recents: Vec<Recent>,
    pub(super) recoveries: Vec<Recovery>,
    pub(super) lists_loaded: bool,
    pub(super) path: Option<PathBuf>,
    file_action: FileAction,
    pub(super) notice: Option<String>,
    worker: Worker,
    baseline: Option<Document>,
    edited: bool,
    recovery_slot: RecoverySlot,
    recovery_current: bool,
    autosave: Option<Task<()>>,
    latest_draft: Rc<RefCell<Option<Arc<Draft>>>>,
    quit_hook_registered: Cell<bool>,
    refresh_request: Cell<u64>,
    exporting: bool,
}

impl Projects {
    pub(super) fn new() -> Self {
        Self {
            recents: Vec::new(),
            recoveries: Vec::new(),
            lists_loaded: false,
            path: None,
            file_action: FileAction::Idle,
            notice: None,
            worker: Worker(None),
            baseline: None,
            edited: false,
            recovery_slot: RecoverySlot::default(),
            recovery_current: false,
            autosave: None,
            latest_draft: Rc::default(),
            quit_hook_registered: Cell::new(false),
            refresh_request: Cell::new(0),
            exporting: false,
        }
    }

    #[cfg(test)]
    pub(super) fn in_directory(root: PathBuf) -> Self {
        Self {
            worker: Worker(Some(root)),
            ..Self::new()
        }
    }

    pub(super) fn is_dirty(&self, document: &Document) -> bool {
        self.baseline
            .as_ref()
            .map_or(self.edited, |baseline| baseline != document)
    }

    /// The app data root for this workspace, overridden per test.
    pub(super) fn data_root(&self) -> Result<PathBuf, String> {
        self.worker
            .0
            .clone()
            .map_or_else(storage::data_directory, Ok)
    }

    pub(super) fn reference_directory(&self) -> Result<PathBuf, String> {
        self.data_root()
    }

    pub(super) fn edits_blocked(&self) -> bool {
        self.file_action == FileAction::Blocking
    }

    pub(super) fn file_action_pending(&self) -> bool {
        self.file_action != FileAction::Idle
    }

    pub(super) fn status(&self, document: &Document) -> String {
        if matches!(self.file_action, FileAction::Save { .. }) {
            return "Saving…".into();
        }
        let dirty = self.is_dirty(document);
        let label = match (self.path.is_some(), dirty) {
            (true, false) => "Saved",
            (true, true) => "Unsaved changes",
            (false, _) => "Unsaved draft",
        };
        if dirty && self.recovery_current {
            format!("{label} · Recovery draft saved")
        } else {
            label.into()
        }
    }

    pub(super) fn refresh(&self, _window: &Window, cx: &mut Context<Workspace>) {
        if !self.quit_hook_registered.replace(true) {
            let worker = self.worker.clone();
            let latest = self.latest_draft.clone();
            // GPUI may remove the last window before delivering app quit. The hook must
            // retain the draft independently of the view and its debounce task.
            gpui_kit::App::on_app_quit(cx, move |_| {
                let worker = worker.clone();
                let draft = latest.borrow_mut().take().filter(|draft| draft.dirty);
                async move {
                    if let Some(draft) = draft
                        && let Err(error) = worker.run(move |io| draft.flush(io)).await
                    {
                        eprintln!(
                            "Lustrine could not preserve the recovery draft on quit: {error}"
                        );
                    }
                }
            })
            .detach();
        }
        // Construction has reserved the entity but has not installed the Workspace yet.
        if self.baseline.is_none() && !self.edited {
            let view = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = view.update(cx, |this, _| {
                    if this.projects.baseline.is_none() && !this.projects.edited {
                        this.projects.baseline = Some(this.history.document().clone());
                        this.track_recovery_draft();
                    }
                });
            });
        }
        self.refresh_lists(cx);
    }

    fn refresh_lists(&self, cx: &mut Context<Workspace>) {
        let request = self.refresh_request.get() + 1;
        self.refresh_request.set(request);
        let worker = self.worker.clone();
        cx.spawn(async move |view, cx| {
            let result = worker
                .run(|io| Ok((io.store().and_then(Store::recents), io.recoveries())))
                .await;
            let _ = view.update(cx, |this, cx| {
                let projects = &mut this.projects;
                if projects.refresh_request.get() != request {
                    return;
                }
                projects.lists_loaded = true;
                match result {
                    Ok((recents, recoveries)) => {
                        match recents {
                            Ok(recents) => projects.recents = recents,
                            Err(error) => projects.list_error(error),
                        }
                        match recoveries {
                            Ok((recoveries, warnings)) => {
                                projects.recoveries = recoveries;
                                for warning in warnings {
                                    projects.list_error(warning);
                                }
                            }
                            Err(error) => projects.list_error(error),
                        }
                    }
                    Err(error) => projects.list_error(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn list_error(&mut self, error: String) {
        if let Some(notice) = &mut self.notice {
            if !notice.contains(&error) {
                notice.push('\n');
                notice.push_str(&error);
            }
        } else {
            self.notice = Some(error);
        }
    }

    fn begin(&mut self, action: FileAction, cx: &mut Context<Workspace>) -> bool {
        if self.file_action_pending() {
            return false;
        }
        self.file_action = action;
        if self.edits_blocked() {
            self.notice = None;
        }
        cx.notify();
        true
    }
}

impl Workspace {
    pub(crate) fn new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_project(Switch::New, window, cx);
    }

    pub(super) fn open_sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_project(Switch::Sample, window, cx);
    }

    pub(crate) fn open_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_project(Switch::Pick { import: false }, window, cx);
    }

    pub(crate) fn import_latex_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_project(Switch::Pick { import: true }, window, cx);
    }

    pub(crate) fn open_recent(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.screen == Screen::Browsing && self.projects.path.as_ref() == Some(&path) {
            self.resume_project(window, cx);
        } else {
            self.switch_project(Switch::Open(path), window, cx);
        }
    }

    pub(crate) fn recover_document(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switch_project(Switch::Recover(id), window, cx);
    }

    pub(crate) fn close_project_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.file_action_pending() || self.projects.exporting {
            self.projects.notice =
                Some("Wait for the current file action to finish before closing.".into());
            cx.notify();
            return;
        }
        self.switch_project(Switch::Close, window, cx);
    }

    fn switch_project(&mut self, target: Switch, window: &mut Window, cx: &mut Context<Self>) {
        if !self.projects.begin(FileAction::Blocking, cx) {
            return;
        }
        let worker = self.projects.worker.clone();
        let picker = if let Switch::Pick { import } = target {
            let prompt = if import {
                "Import LaTeX Folder or ZIP"
            } else {
                "Open Lustrine Project"
            };
            Some((
                import,
                cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: import,
                    multiple: false,
                    prompt: Some(prompt.into()),
                }),
            ))
        } else {
            None
        };
        cx.spawn_in(window, async move |view, cx| {
            let mut submitted = false;
            let result = async {
                let target = if let Some((import, picker)) = picker {
                    let paths = picker
                        .await
                        .map_err(|_| "The open dialog stopped responding.".to_string())?
                        .map_err(|error| format!("Could not open the project picker: {error}"))?;
                    let Some(path) = paths.and_then(|paths| paths.into_iter().next()) else {
                        return Ok(None);
                    };
                    if import {
                        Switch::Import(path)
                    } else {
                        Switch::Open(path)
                    }
                } else {
                    target
                };
                let draft = view
                    .update_in(cx, |this, _, _| this.prepare_file_transition())
                    .map_err(|error| error.to_string())?;
                submitted = true;
                worker
                    .run(move |io| target.apply(io, &draft))
                    .await
                    .map(Some)
            }
            .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.projects.file_action = FileAction::Idle;
                match result {
                    Ok(Some(Switched::Close)) => {
                        this.projects.latest_draft.borrow_mut().take();
                        window.remove_window();
                    }
                    Ok(Some(Switched::Document {
                        document,
                        origin,
                        notice,
                    })) => {
                        let document = *document;
                        let preview_without_prompt =
                            matches!(origin, Origin::New | Origin::Sample | Origin::Open(_));
                        let imported = matches!(origin, Origin::Import);
                        let needs_save = matches!(origin, Origin::Recovery | Origin::Import);
                        this.projects.path = if let Origin::Open(path) = origin {
                            Some(path)
                        } else {
                            None
                        };
                        this.projects.baseline = (!needs_save).then(|| document.clone());
                        this.projects.edited = needs_save;
                        this.projects.recovery_current = false;
                        this.projects.recovery_slot = RecoverySlot::default();
                        this.projects.notice = notice;
                        this.screen = Screen::Editing;
                        this.replace_document(document, window, cx);
                        this.focus_body(window, cx);
                        this.track_recovery_draft();
                        if imported {
                            this.schedule_autosave(cx);
                        }
                        this.projects.refresh_lists(cx);
                        // Explicitly opening a saved project opts into preview. Import
                        // and recovery still require confirmation before running TeX.
                        this.trusted = preview_without_prompt;
                        this.request_live_preview(window, cx);
                    }
                    Ok(None) => (),
                    Err(error) => {
                        this.projects.notice = Some(error);
                        if submitted {
                            this.schedule_autosave(cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn save_document(
        &mut self,
        save_as: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.screen != Screen::Editing
            || !self.projects.begin(FileAction::Save { revision: None }, cx)
        {
            return;
        }
        let worker = self.projects.worker.clone();
        let known_path = (!save_as).then(|| self.projects.path.clone()).flatten();
        let replace = known_path.is_some();
        let picker = known_path.is_none().then(|| {
            let document = self.history.document();
            let name = if document.imported_latex().is_some() {
                document.title.as_str()
            } else {
                "Untitled"
            };
            let suggested_name = format!("{name}.{PROJECT_EXTENSION}");
            cx.prompt_for_new_path(
                picker_directory(self.projects.path.as_deref()),
                Some(&suggested_name),
            )
        });
        cx.spawn_in(window, async move |view, cx| {
            let mut submitted = false;
            let result = async {
                let path = if let Some(picker) = picker {
                    let path = picker
                        .await
                        .map_err(|_| "The save dialog stopped responding.".to_string())?
                        .map_err(|error| format!("Could not open the save dialog: {error}"))?;
                    let Some(path) = path else { return Ok(None) };
                    project_save_path(path)
                } else {
                    known_path.expect("save without a picker has a known path")
                };
                let (draft, baseline) = view
                    .update_in(cx, |this, _, _| {
                        let draft = this.prepare_file_transition();
                        this.projects.file_action = FileAction::Save {
                            revision: Some(draft.revision),
                        };
                        let baseline = replace.then(|| this.projects.baseline.clone()).flatten();
                        (draft, baseline)
                    })
                    .map_err(|error| error.to_string())?;
                submitted = true;
                worker
                    .run(move |io| save(io, path, baseline.as_ref(), &draft))
                    .await
                    .map(Some)
            }
            .await;
            let _ = view.update_in(cx, |this, _, cx| {
                this.projects.file_action = FileAction::Idle;
                match result {
                    Ok(Some((path, document, notice))) => {
                        this.projects.path = Some(path);
                        this.projects.baseline = Some(document);
                        this.projects.recovery_current = false;
                        this.projects.notice = notice;
                        this.track_recovery_draft();
                        if this.projects.is_dirty(this.history.document()) {
                            this.schedule_autosave(cx);
                        }
                        this.projects.refresh_lists(cx);
                    }
                    Ok(None) => (),
                    Err(error) => {
                        this.projects.notice = Some(error);
                        if submitted {
                            this.track_recovery_draft();
                            this.schedule_autosave(cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn discard_recovery(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.projects.begin(FileAction::Blocking, cx) {
            return;
        }
        let worker = self.projects.worker.clone();
        let location = self
            .projects
            .recoveries
            .iter()
            .find(|draft| draft.id == id)
            .and_then(|draft| draft.path.as_ref())
            .map_or_else(
                || "Unsaved project".into(),
                |path| path.display().to_string(),
            );
        let prompt = format!(
            "{location}\nDraft: {id}\n\nThis removes the recovery snapshot, not any named project file."
        );
        let confirm = window.prompt(
            PromptLevel::Warning,
            "Discard this recovery draft?",
            Some(&prompt),
            &["Discard Recovery", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            let result = if confirm.await == Ok(0) {
                let Ok(draft) = view.update_in(cx, |this, _, _| this.prepare_file_transition())
                else {
                    return;
                };
                worker
                    .run(move |io| draft.slot.discard(&io.recovery()?, id))
                    .await
                    .map(Some)
            } else {
                Ok(None)
            };
            let _ = view.update_in(cx, |this, _, cx| {
                this.projects.file_action = FileAction::Idle;
                match result {
                    Ok(Some(Some(discarded_revision))) => {
                        this.projects.recovery_current = false;
                        if this.history.revision() > discarded_revision {
                            this.schedule_autosave(cx);
                        }
                    }
                    Ok(Some(None)) => this.schedule_autosave(cx),
                    Ok(None) => (),
                    Err(error) => {
                        this.projects.notice = Some(error);
                        this.schedule_autosave(cx);
                    }
                }
                this.projects.refresh_lists(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn export_document(
        &mut self,
        pdf: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.screen != Screen::Editing
            || self.projects.exporting
            || !self.projects.begin(FileAction::Blocking, cx)
        {
            return;
        }
        let document = self.history.document().clone();
        let worker = self.projects.worker.clone();
        let directory = picker_directory(self.projects.path.as_deref()).to_path_buf();
        let trust = pdf.then(|| {
            window.prompt(
                PromptLevel::Warning,
                "Trust this document for PDF export?",
                Some("PDF export runs LuaLaTeX. Even with shell escape disabled, LaTeX can access files as your user. Export only documents you trust."),
                &["Export PDF", "Cancel"],
                cx,
            )
        });
        let extension = if pdf {
            "pdf"
        } else if document.latex_project.is_some() {
            "zip"
        } else {
            "tex"
        };
        cx.spawn_in(window, async move |view, cx| {
            let selection = async {
                if let Some(trust) = trust
                    && trust.await != Ok(0)
                {
                    return Ok(None);
                }
                let name = format!("Untitled.{extension}");
                let picker = view
                    .update_in(cx, |_, _, cx| {
                        cx.prompt_for_new_path(&directory, Some(&name))
                    })
                    .map_err(|error| error.to_string())?;
                picker
                    .await
                    .map_err(|_| "The export dialog stopped responding.".to_string())?
                    .map(|path| path.map(|path| with_extension(path, extension)))
                    .map_err(|error| format!("Could not open the export dialog: {error}"))
            }
            .await;
            let Ok(path) = view.update_in(cx, |this, _, cx| {
                this.projects.file_action = FileAction::Idle;
                let path = match selection {
                    Ok(path) => path,
                    Err(error) => {
                        this.projects.notice = Some(error);
                        None
                    }
                };
                this.projects.exporting = path.is_some();
                cx.notify();
                path
            }) else {
                return;
            };
            let Some(path) = path else { return };
            let result = if pdf {
                run_pdf(document, path).await
            } else {
                worker
                    .run(move |_| {
                        let source = document.generate().source;
                        if let Some(bundle) = &document.latex_project {
                            export::latex_zip(&source, bundle, &path)?;
                        } else {
                            export::latex(&source, &path, false)?;
                        }
                        Ok(path)
                    })
                    .await
            };
            let _ = view.update_in(cx, |this, _, cx| {
                this.projects.exporting = false;
                let notice = match result {
                    Ok(path) => format!("Exported to {}.", path.display()),
                    Err(error) => format!("Export failed: {error}"),
                };
                // An edit, save, or switch can finish while LuaLaTeX is running.
                if let Some(previous) = this.projects.notice.as_mut() {
                    previous.push('\n');
                    previous.push_str(&notice);
                } else {
                    this.projects.notice = Some(notice);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn autosave_document(&mut self, cx: &mut Context<Self>) {
        self.projects.edited = true;
        self.projects.recovery_current = false;
        self.projects.notice = None;
        self.track_recovery_draft();
        // The save already uses the serial worker. Wait for its result before
        // autosaving newer edits against the resulting path and baseline.
        if !matches!(
            self.projects.file_action,
            FileAction::Save { revision: Some(_) }
        ) {
            self.schedule_autosave(cx);
        }
        cx.notify();
    }

    fn prepare_file_transition(&mut self) -> Arc<Draft> {
        // A job already queued by the timer finishes first on the serial worker;
        // dropping the task prevents a waiting timer from queuing behind us.
        self.projects.autosave.take();
        self.projects
            .latest_draft
            .borrow()
            .clone()
            .unwrap_or_else(|| Arc::new(self.recovery_draft()))
    }

    fn track_recovery_draft(&self) {
        *self.projects.latest_draft.borrow_mut() = Some(Arc::new(self.recovery_draft()));
    }

    fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(AUTOSAVE_DELAY);
        let worker = self.projects.worker.clone();
        let latest = self.projects.latest_draft.clone();
        self.projects.autosave = Some(cx.spawn(async move |view, cx| {
            timer.await;
            let Some(draft) = latest.borrow().clone() else {
                return;
            };
            let result = worker.run(move |io| draft.flush(io)).await;
            let _ =
                view.update(cx, |this, cx| {
                    match result {
                        Ok(wrote) => {
                            this.projects.recovery_current = wrote;
                            if this.projects.notice.as_deref().is_some_and(|notice| {
                                notice.starts_with("Recovery autosave failed:")
                            }) {
                                this.projects.notice = None;
                            }
                            if wrote {
                                this.projects.refresh_lists(cx);
                            }
                        }
                        Err(error) => {
                            this.projects.recovery_current = false;
                            if this.projects.notice.as_deref().is_none_or(|notice| {
                                notice.starts_with("Recovery autosave failed:")
                            }) {
                                this.projects.notice =
                                    Some(format!("Recovery autosave failed: {error}"));
                            }
                        }
                    }
                    cx.notify();
                });
        }));
    }

    fn recovery_draft(&self) -> Draft {
        let document = self.history.document();
        let revision = self.history.revision();
        // Quit can flush this draft before the save result reaches the UI. An
        // edit back to the old baseline may still differ from the pending save.
        let newer_than_save = matches!(
            self.projects.file_action,
            FileAction::Save { revision: Some(saving) } if revision > saving
        );
        Draft {
            document: document.clone(),
            path: self.projects.path.clone(),
            revision,
            dirty: self.projects.is_dirty(document) || newer_than_save,
            slot: self.projects.recovery_slot.clone(),
        }
    }
}

#[derive(Clone)]
struct RecoverySlot(Arc<Mutex<RecoverySession>>);

struct RecoverySession {
    id: Uuid,
    published: Option<RecoveryVersion>,
    durable_save: Option<u64>,
}

impl Default for RecoverySlot {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(RecoverySession {
            id: Uuid::new_v4(),
            published: None,
            durable_save: None,
        })))
    }
}

struct RecoveryVersion {
    document: Document,
    path: Option<PathBuf>,
    revision: u64,
}

impl RecoveryVersion {
    fn still_on_disk(&self, store: &RecoveryStore) -> bool {
        store
            .load_recovery(self.document.id)
            .is_ok_and(|(document, path)| document == self.document && path == self.path)
    }
}

impl RecoverySlot {
    // Only the storage worker locks a slot, so a filesystem operation never delays the UI.
    fn discard(&self, store: &RecoveryStore, id: Uuid) -> Result<Option<u64>, String> {
        let mut session = self
            .0
            .lock()
            .expect("recovery slot used on the storage worker");
        store.clear_recovery(id)?;
        Ok(if session.id == id {
            session.published.take().map(|snapshot| snapshot.revision)
        } else {
            None
        })
    }

    fn mark_durable_save(&self, revision: u64) {
        // Quit may enqueue a captured draft before the UI receives the Save reply.
        self.0
            .lock()
            .expect("recovery slot used on the storage worker")
            .durable_save = Some(revision);
    }

    fn clear_after_save(&self, store: &RecoveryStore) -> Result<(), String> {
        let mut session = self
            .0
            .lock()
            .expect("recovery slot used on the storage worker");
        if let Some(snapshot) = session.published.as_ref()
            && snapshot.still_on_disk(store)
        {
            store.clear_recovery(session.id)?;
        }
        session.published = None;
        Ok(())
    }
}

struct Draft {
    document: Document,
    path: Option<PathBuf>,
    revision: u64,
    dirty: bool,
    slot: RecoverySlot,
}

impl Draft {
    fn flush(&self, io: &mut ProjectIo<'_>) -> Result<bool, String> {
        let mut session = self
            .slot
            .0
            .lock()
            .expect("recovery slot used on the storage worker");
        if session
            .durable_save
            .is_some_and(|saved| self.revision <= saved)
            || (!self.dirty && session.published.is_none())
        {
            return Ok(false);
        }
        let store = &io.recovery()?;
        let mut document = self.document.clone();
        document.id = session.id;
        if let Some(snapshot) = session
            .published
            .as_ref()
            .filter(|snapshot| snapshot.still_on_disk(store))
        {
            if snapshot.revision == self.revision
                && snapshot.path == self.path
                && snapshot.document == document
            {
                return Ok(true);
            }
        } else if !self.dirty {
            return Ok(false);
        } else {
            let (entries, warnings) = store.list_recoveries()?;
            // The UUID is independent of the project ID. Re-key if our previous
            // snapshot vanished or changed, or if our initial UUID is occupied.
            if session.published.take().is_some() || !warnings.is_empty() {
                session.id = Uuid::new_v4();
            }
            while entries.iter().any(|entry| entry.id == session.id)
                || document.blocks.iter().any(|block| block.id == session.id)
                || session.id == self.document.id
            {
                session.id = Uuid::new_v4();
            }
            document.id = session.id;
        }
        store.write_recovery(&document, self.path.as_deref(), self.revision)?;
        session.published = Some(RecoveryVersion {
            document,
            path: self.path.clone(),
            revision: self.revision,
        });
        Ok(true)
    }
}

enum Switch {
    New,
    Sample,
    Pick { import: bool },
    Open(PathBuf),
    Import(PathBuf),
    Recover(Uuid),
    Close,
}

enum Origin {
    New,
    Sample,
    Open(PathBuf),
    Import,
    Recovery,
}

enum Switched {
    Document {
        document: Box<Document>,
        origin: Origin,
        notice: Option<String>,
    },
    Close,
}

impl Switch {
    fn apply(self, io: &mut ProjectIo<'_>, draft: &Draft) -> Result<Switched, String> {
        let (document, origin) = match self {
            Self::New => (Document::new(), Origin::New),
            Self::Sample => (Document::example(), Origin::Sample),
            Self::Open(path) => {
                let path = absolute_entry(path)?;
                let metadata = fs::metadata(&path)
                    .map_err(|error| format!("Could not open {}: {error}", path.display()))?;
                if !metadata.is_file() {
                    return Err(format!("{} is not a regular project file.", path.display()));
                }
                (storage::load_project(&path)?, Origin::Open(path))
            }
            Self::Import(path) => (latex_project::import(&path)?, Origin::Import),
            Self::Recover(id) => {
                let (mut document, _) = io.recovery()?.load_recovery(id)?;
                document.id = Uuid::new_v4();
                (document, Origin::Recovery)
            }
            Self::Close => {
                preserve(io, draft)?;
                return Ok(Switched::Close);
            }
            Self::Pick { .. } => unreachable!("resolve the picker before switching projects"),
        };
        preserve(io, draft)?;
        let notice = match &origin {
            Origin::Open(path) => io
                .store()
                .and_then(|store| store.record_recent(path, &document))
                .err()
                .map(|error| format!("Opened the project, but could not update recents: {error}")),
            Origin::Recovery => {
                Some("Opened an unsaved recovery copy. Save it as a new project to keep it.".into())
            }
            Origin::Import => {
                Some("Imported an unsaved LaTeX project. Choose Save to create a .lus file.".into())
            }
            Origin::New | Origin::Sample => None,
        };
        Ok(Switched::Document {
            document: Box::new(document),
            origin,
            notice,
        })
    }
}

fn preserve(io: &mut ProjectIo<'_>, draft: &Draft) -> Result<(), String> {
    let result = draft.flush(io);
    if draft.dirty {
        result.map_err(|error| format!("Kept the current document open because its recovery draft could not be saved: {error}"))?;
    }
    Ok(())
}

fn save(
    io: &mut ProjectIo<'_>,
    path: PathBuf,
    baseline: Option<&Document>,
    draft: &Draft,
) -> Result<(PathBuf, Document, Option<String>), String> {
    // A named save can be interrupted while staging or waiting for the commit
    // lock. Keep the latest edits in recovery before touching that destination.
    let recovery_warning = draft
        .flush(io)
        .err()
        .map(|error| format!("Could not preserve the recovery draft: {error}"));
    let publish = || {
        let path = absolute_entry(path)?;
        let durability = storage::save_checked(&path, &draft.document, baseline)?;
        Ok::<_, String>((path, durability))
    };
    let (path, durability) = publish().map_err(|error| match &recovery_warning {
        Some(warning) => format!("{error}\n{warning}"),
        None => error,
    })?;
    let mut warnings: Vec<_> = recovery_warning.into_iter().collect();
    if let Some(warning) = &durability {
        warnings.push(format!(
            "Could not confirm the project is durable: {warning}"
        ));
    } else {
        draft.slot.mark_durable_save(draft.revision);
    }
    match io.store() {
        Ok(store) => {
            if let Err(error) = store.record_recent(&path, &draft.document) {
                warnings.push(format!("Could not update recents: {error}"));
            }
        }
        Err(error) => warnings.push(format!("Could not open local project history: {error}")),
    }
    if durability.is_none()
        && let Err(error) = io
            .recovery()
            .and_then(|store| draft.slot.clear_after_save(&store))
    {
        warnings.push(format!("Could not clear the recovery draft: {error}"));
    }
    let notice = (!warnings.is_empty()).then(|| format!("Project saved. {}", warnings.join("\n")));
    Ok((path, draft.document.clone(), notice))
}

fn picker_directory(path: Option<&Path>) -> &Path {
    path.and_then(Path::parent)
        .unwrap_or_else(|| Path::new("."))
}

fn project_save_path(path: PathBuf) -> PathBuf {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lustrine"))
    {
        return path.with_extension(PROJECT_EXTENSION);
    }
    with_extension(path, PROJECT_EXTENSION)
}

fn with_extension(mut path: PathBuf, extension: &str) -> PathBuf {
    if path
        .extension()
        .is_none_or(|current| !current.eq_ignore_ascii_case(extension))
    {
        path.add_extension(extension);
    }
    path
}

fn absolute_entry(path: PathBuf) -> Result<PathBuf, String> {
    let error = |error| format!("Could not resolve {}: {error}", path.display());
    let absolute = path::absolute(&path).map_err(error)?;
    let name = absolute
        .file_name()
        .ok_or_else(|| format!("Choose a project filename, not {}.", path.display()))?;
    let parent = absolute
        .parent()
        .expect("absolute path with a filename has a parent");
    // Resolve parent aliases but retain the exact final entry chosen in the picker.
    Ok(parent.canonicalize().map_err(error)?.join(name))
}

async fn run_pdf(document: Document, path: PathBuf) -> Result<PathBuf, String> {
    let (reply, result) = oneshot::channel();
    thread::Builder::new()
        .name("lustrine-export-pdf".into())
        .spawn(move || {
            let source = document.generate().source;
            let _ = reply.send(
                export::pdf(&source, document.latex_project.as_deref(), &path, false)
                    .map(|()| path),
            );
        })
        .map_err(|error| format!("Could not start PDF export: {error}"))?;
    result
        .await
        .map_err(|_| "The PDF export worker stopped.".to_string())?
}

#[derive(Clone)]
struct Worker(Option<PathBuf>);

type Job = Box<dyn FnOnce(&mut StoreCache) + Send>;
type StoreCache = Option<(Option<PathBuf>, Store)>;
static STORAGE_WORKER: OnceLock<Result<mpsc::Sender<Job>, String>> = OnceLock::new();

impl Worker {
    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut ProjectIo<'_>) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let sender = STORAGE_WORKER.get_or_init(|| {
            let (sender, jobs) = mpsc::channel::<Job>();
            thread::Builder::new()
                .name("lustrine-project-storage".into())
                .spawn(move || {
                    let mut cache = None;
                    for job in jobs {
                        job(&mut cache);
                    }
                })
                .map_err(|error| format!("Could not start project storage: {error}"))?;
            Ok(sender)
        });
        let root = self.0.clone();
        let (reply, result) = oneshot::channel();
        sender
            .as_ref()
            .map_err(Clone::clone)?
            .send(Box::new(move |cache| {
                let _ = reply.send(work(&mut ProjectIo { root, cache }));
            }))
            .map_err(|_| "The project storage worker stopped.".to_string())?;
        result
            .await
            .map_err(|_| "The project storage worker did not return a result.".to_string())?
    }
}

struct ProjectIo<'a> {
    root: Option<PathBuf>,
    cache: &'a mut StoreCache,
}

impl ProjectIo<'_> {
    fn recoveries(&self) -> Result<(Vec<Recovery>, Vec<String>), String> {
        self.recovery()?.list_recoveries()
    }

    fn recovery(&self) -> Result<RecoveryStore, String> {
        match &self.root {
            Some(root) => RecoveryStore::open(root),
            None => RecoveryStore::open_default(),
        }
    }

    fn store(&mut self) -> Result<&Store, String> {
        if !self
            .cache
            .as_ref()
            .is_some_and(|(root, _)| root == &self.root)
        {
            let store = match &self.root {
                Some(root) => Store::open(root),
                None => Store::open_default(),
            }?;
            *self.cache = Some((self.root.clone(), store));
        }
        Ok(&self.cache.as_ref().expect("storage was opened").1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, WindowHandle};
    use std::time::Instant;

    fn workspace(app: &mut TestAppContext, root: &Path) -> WindowHandle<Workspace> {
        app.background_executor.allow_parking();
        app.update(|cx| {
            gpui_kit::init(cx);
        });
        app.add_window(|window, cx| {
            Workspace::with_projects(
                Projects::in_directory(root.into()),
                Default::default(),
                window,
                cx,
            )
        })
    }

    #[gpui::test]
    fn quit_flushes_the_latest_draft_before_debounce(app: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let window = workspace(app, root.path());
        window
            .update(app, |view, window, cx| {
                assert!(view.edit(|document| document.title = "First edit".into(), cx));
                assert!(view.edit(|document| document.title = "Latest edit".into(), cx));
                view.save_document(false, window, cx);
            })
            .unwrap();
        assert!(app.did_prompt_for_new_path());
        let recovery = RecoveryStore::open(root.path()).unwrap();
        assert!(recovery.list_recoveries().unwrap().0.is_empty());
        app.update(gpui::App::shutdown);
        let (recoveries, warnings) = recovery.list_recoveries().unwrap();
        assert!(warnings.is_empty());
        assert_eq!(recoveries.len(), 1);
        assert_eq!(recoveries[0].title, "Latest edit");
    }

    #[gpui::test]
    fn autosave_continues_while_open_picker_is_pending(app: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let window = workspace(app, root.path());
        window
            .update(app, |view, window, cx| {
                assert!(view.edit(|document| document.title = "Draft before picker".into(), cx));
                view.open_project(window, cx);
            })
            .unwrap();
        app.run_until_parked();
        app.background_executor.advance_clock(AUTOSAVE_DELAY);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !window
            .update(app, |view, _, _| view.projects.recovery_current)
            .unwrap()
        {
            app.run_until_parked();
            assert!(
                Instant::now() < deadline,
                "autosave waited for the open picker"
            );
            thread::sleep(Duration::from_millis(5));
        }
        assert!(app.did_prompt_for_paths());
        assert_eq!(
            RecoveryStore::open(root.path())
                .unwrap()
                .list_recoveries()
                .unwrap()
                .0[0]
                .title,
            "Draft before picker"
        );
        app.simulate_path_prompt_response(|_| None);
        app.run_until_parked();
        assert!(
            !window
                .update(app, |view, _, _| view.projects.file_action_pending())
                .unwrap()
        );
    }

    fn dirty_draft(document: Document) -> Draft {
        Draft {
            document,
            revision: 1,
            path: None,
            dirty: true,
            slot: RecoverySlot::default(),
        }
    }

    #[test]
    fn switch_requires_recovery_before_replacing_a_dirty_document() {
        let root = tempfile::tempdir().unwrap();
        let blocked = root.path().join("blocked");
        fs::write(&blocked, "cannot open this as a data directory").unwrap();
        let mut io = ProjectIo {
            root: Some(blocked),
            cache: &mut None,
        };
        let mut draft = dirty_draft(Document::new());
        draft.document.title = "Still in memory".into();
        let Err(error) = Switch::New.apply(&mut io, &draft) else {
            panic!("switch succeeded without recovery")
        };
        assert!(error.contains("Kept the current document open"));
        assert_eq!(draft.document.title, "Still in memory");
    }

    #[test]
    fn durable_save_prevents_a_late_shutdown_draft_from_reappearing() {
        let root = tempfile::tempdir().unwrap();
        let mut io = ProjectIo {
            root: Some(root.path().into()),
            cache: &mut None,
        };
        let draft = dirty_draft(Document::new());
        assert!(draft.flush(&mut io).unwrap());
        let path = root.path().join("Project.lustrine");
        save(&mut io, path, None, &draft).unwrap();
        assert!(!draft.flush(&mut io).unwrap());
        assert!(io.recoveries().unwrap().0.is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn named_save_preserves_the_latest_draft_before_waiting_for_commit() {
        let root = tempfile::tempdir().unwrap();
        let projects = root.path().join("projects");
        fs::create_dir(&projects).unwrap();
        let path = projects.join("New project.lustrine");
        let lock = fs::File::open(&projects).unwrap();
        lock.lock().unwrap();
        let work_root = root.path().to_path_buf();
        let work_path = path.clone();
        let worker = thread::spawn(move || {
            let mut io = ProjectIo {
                root: Some(work_root),
                cache: &mut None,
            };
            let mut draft = dirty_draft(Document::new());
            draft.document.title = "Most recent edit".into();
            save(&mut io, work_path, None, &draft)
        });
        let recovery = RecoveryStore::open(root.path()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let (entries, warnings) = recovery.list_recoveries().unwrap();
            assert!(warnings.is_empty());
            if let Some(entry) = entries.first() {
                assert_eq!(
                    recovery.load_recovery(entry.id).unwrap().0.title,
                    "Most recent edit"
                );
                assert!(!path.exists());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "save reached the commit lock before recovery was durable"
            );
            thread::sleep(Duration::from_millis(10));
        }
        drop(lock);
        worker.join().unwrap().unwrap();
        assert_eq!(
            storage::load_project(&path).unwrap().title,
            "Most recent edit"
        );
        assert!(recovery.list_recoveries().unwrap().0.is_empty());
    }

    #[test]
    fn recovery_ids_are_session_scoped_and_recover_as_unsaved_copies() {
        let root = tempfile::tempdir().unwrap();
        let mut io = ProjectIo {
            root: Some(root.path().into()),
            cache: &mut None,
        };
        let mut first = dirty_draft(Document::new());
        first.document.title = "First session".into();
        let mut second = dirty_draft(first.document.clone());
        second.document.title = "Second session".into();
        first.flush(&mut io).unwrap();
        second.flush(&mut io).unwrap();
        let (entries, warnings) = io.recoveries().unwrap();
        assert!(warnings.is_empty());
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|entry| entry.id != first.document.id));
        let first_id = entries
            .iter()
            .find(|entry| entry.title == "First session")
            .unwrap()
            .id;
        let second_id = entries
            .iter()
            .find(|entry| entry.title == "Second session")
            .unwrap()
            .id;
        second.document.title = "Updated second session".into();
        second.revision += 1;
        let Switched::Document {
            document,
            origin: Origin::Recovery,
            ..
        } = Switch::Recover(first_id).apply(&mut io, &second).unwrap()
        else {
            panic!("expected a recovered copy")
        };
        assert_eq!(document.title, "First session");
        assert_ne!(document.id, first_id);
        assert_ne!(document.id, first.document.id);
        let store = io.recovery().unwrap();
        assert_eq!(
            store.load_recovery(first_id).unwrap().0.title,
            "First session"
        );
        assert_eq!(
            store.load_recovery(second_id).unwrap().0.title,
            "Updated second session"
        );
    }
}
