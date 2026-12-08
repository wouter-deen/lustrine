use std::{
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use gpui::{
    AppContext as _, Bounds, Entity, Focusable as _, Modifiers, MouseButton, Pixels,
    TestAppContext, VisualTestContext, WindowBounds, WindowOptions, point, px, size,
};

use super::{EditTarget, Projects, Workspace};
use crate::{
    document::{BlockKind, Document},
    preview::{Frame, Timing, Update},
    storage,
};

fn open_workspace(
    cx: &TestAppContext,
    width: Pixels,
    root: &Path,
) -> (Entity<Workspace>, VisualTestContext) {
    cx.background_executor.allow_parking();
    let (window, workspace) = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply(cx);
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(width, px(760.)),
                ))),
                ..WindowOptions::default()
            },
            cx,
            |window, cx| {
                cx.new(|cx| {
                    Workspace::with_projects(Projects::in_directory(root.to_path_buf()), window, cx)
                })
            },
        )
        .expect("open workspace")
    });
    let visual = VisualTestContext::from_window(window, cx);
    visual.run_until_parked();
    (workspace, visual)
}

#[gpui::test]
#[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
fn live_button_renders_two_pages_and_follows_an_edit(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    let button = bounds(&mut cx, "typeset-control");
    cx.simulate_click(button.center(), Modifiers::default());
    wait_for_frame(&workspace, &mut cx, 0);
    cx.update(|_, cx| {
        let workspace = workspace.read(cx);
        let pages = &workspace.frame.as_ref().unwrap().pages;
        assert_eq!(pages.len(), 2);
        assert!(
            pages
                .iter()
                .all(|page| matches!(page.drawing, crate::preview::Drawing::Native(_)))
        );
    });
    let document = bounds(&mut cx, "current-document");
    cx.simulate_click(document.center(), Modifiers::default());
    cx.update(|window, cx| {
        let draft = workspace.read(cx).draft.clone();
        let value = draft
            .read(cx)
            .value()
            .to_string()
            .replacen("careful", "precise", 1);
        draft.update(cx, |draft, cx| draft.replace_all(value, window, cx));
    });
    wait_for_frame(&workspace, &mut cx, 1);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(view.history.document().blocks[0].text.contains("precise"));
        assert!(
            view.frame
                .as_ref()
                .unwrap()
                .pages
                .iter()
                .all(|page| matches!(page.drawing, crate::preview::Drawing::Native(_)))
        );
    });
    let button = bounds(&mut cx, "typeset-control");
    cx.simulate_click(button.center(), Modifiers::default());
    let mut done = cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(view.flight.borrow().is_none());
        view.stopping.borrow_mut().pop().unwrap()
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while matches!(
        done.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ) {
        cx.run_until_parked();
        assert!(std::time::Instant::now() < deadline, "engine did not pause");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn wait_for_frame(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, revision: u64) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(40);
    loop {
        cx.run_until_parked();
        let (ready, status) = cx.update(|_, cx| {
            let workspace = workspace.read(cx);
            (
                workspace
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.revision >= revision),
                workspace
                    .message
                    .clone()
                    .unwrap_or_else(|| workspace.preview_status()),
            )
        });
        if ready {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "preview did not reach revision {revision}: {status}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing rendered bounds for {selector}"))
}

#[gpui::test]
fn sidebar_document_focuses_the_draft_and_toggling_preserves_text(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    cx.update(|window, cx| {
        let draft = workspace.read(cx).draft.clone();
        draft.update(cx, |draft, cx| draft.set_value("", window, cx));
    });
    let document = bounds(&mut cx, "current-document");
    cx.simulate_click(document.center(), Modifiers::default());
    cx.update(|window, cx| {
        let draft = workspace.read(cx).draft.read(cx);
        assert!(draft.focus_handle(cx).is_focused(window));
    });
    cx.simulate_input("Coverage text");

    let toggle = bounds(&mut cx, "sidebar-toggle");
    assert!(toggle.center().x < px(600.));
    cx.simulate_click(toggle.center(), Modifiers::default());
    cx.update(|_, cx| assert!(!workspace.read(cx).sidebar_open));
    let toggle = bounds(&mut cx, "sidebar-toggle");
    assert!(toggle.center().x < px(600.));
    cx.simulate_click(toggle.center(), Modifiers::default());
    cx.update(|_, cx| {
        let workspace = workspace.read(cx);
        assert!(workspace.sidebar_open);
        assert_eq!(workspace.draft.read(cx).value().as_str(), "Coverage text");
    });
}

#[gpui::test]
fn dragging_the_divider_resizes_both_panes(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_workspace(cx, px(1200.), data.path());
    let editor = bounds(&mut cx, "editor-pane");
    let preview = bounds(&mut cx, "preview-pane");
    drag_divider(&mut cx, -2., 96.);
    assert!(bounds(&mut cx, "editor-pane").size.width > editor.size.width);
    assert!(bounds(&mut cx, "preview-pane").size.width < preview.size.width);
}

#[gpui::test]
fn narrow_window_keeps_both_panes_visible(cx: &mut TestAppContext) {
    let width = px(860.);
    let data = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_workspace(cx, px(1200.), data.path());
    cx.simulate_resize(size(width, px(540.)));
    cx.run_until_parked();
    drag_divider(&mut cx, 2., -320.);
    assert_eq!(
        bounds(&mut cx, "editor-pane").size.width,
        super::MIN_EDITOR_WIDTH
    );
    drag_divider(&mut cx, -2., 400.);
    assert_eq!(
        bounds(&mut cx, "preview-pane").size.width,
        super::MIN_PREVIEW_WIDTH
    );
    assert_eq!(bounds(&mut cx, "preview-pane").right(), width);

    for _ in 0..2 {
        let toggle = bounds(&mut cx, "sidebar-toggle");
        cx.simulate_click(toggle.center(), Modifiers::default());
        let editor = bounds(&mut cx, "editor-pane");
        let preview = bounds(&mut cx, "preview-pane");
        assert_eq!(editor.right(), preview.left());
        assert_eq!(preview.right(), width);
    }
}

#[gpui::test]
fn file_menu_actions_reach_the_active_workspace(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    cx.update(|window, cx| {
        let handle = window.window_handle();
        cx.set_global(crate::WorkspaceWindow(handle, workspace.downgrade()));
        crate::configure_menus(cx);
        window.activate_window();
    });
    app.run_until_parked();
    app.update(|cx| {
        assert!(
            cx.active_window().is_some(),
            "exercise the menu path with an active window"
        );
        assert!(cx.is_action_available(&crate::OpenProject));
        cx.dispatch_action(&crate::OpenProject);
    });
    assert!(
        app.did_prompt_for_paths(),
        "Open Project must bring up the picker"
    );
    app.simulate_path_prompt_response(|_| None);
    wait_for_file_idle(&workspace, &mut cx);

    app.update(|cx| cx.dispatch_action(&crate::SaveProjectAs));
    assert!(
        app.did_prompt_for_new_path(),
        "Save As must bring up the picker"
    );
    app.simulate_new_path_selection(|_| None);
    wait_for_file_idle(&workspace, &mut cx);

    app.update(|cx| cx.dispatch_action(&crate::ExportLatex));
    wait_for_export_picker(app);
    app.simulate_new_path_selection(|_| None);
    wait_for_file_idle(&workspace, &mut cx);

    app.update(|cx| cx.dispatch_action(&crate::ExportPdf));
    assert!(app.has_pending_prompt(), "Export PDF must ask for trust");
    app.simulate_prompt_answer("Cancel");
    wait_for_file_idle(&workspace, &mut cx);

    let document = bounds(&mut cx, "current-document");
    cx.simulate_click(document.center(), Modifiers::default());
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-o"
    } else {
        "ctrl-o"
    });
    assert!(
        app.did_prompt_for_paths(),
        "Open shortcut must work from the editor"
    );
    app.simulate_path_prompt_response(|_| None);
    wait_for_file_idle(&workspace, &mut cx);
}

#[gpui::test]
#[cfg(unix)]
fn save_shortcut_keeps_the_editor_live_during_a_pending_write(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let projects = data.path().join("projects");
    std::fs::create_dir(&projects).unwrap();
    let path = projects.join("Editing.lus");
    let original = Document::new();
    storage::save_project(&path, &original, false).unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    cx.update(|window, cx| {
        cx.set_global(crate::WorkspaceWindow(
            window.window_handle(),
            workspace.downgrade(),
        ));
        crate::configure_menus(cx);
        workspace.update(cx, |view, cx| view.open_recent(path.clone(), window, cx));
    });
    wait_for_file_idle(&workspace, &mut cx);
    let document = bounds(&mut cx, "current-document");
    cx.simulate_click(document.center(), Modifiers::default());
    cx.simulate_input("Saved snapshot");
    let draft = cx.update(|_, cx| workspace.read(cx).draft.clone());

    let lock = std::fs::File::open(&projects).unwrap();
    lock.lock().unwrap();
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-s"
    } else {
        "ctrl-s"
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.projects.status(view.history.document()), "Saving…");
    });
    cx.simulate_input(" plus later edits");
    cx.update(|window, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.draft, draft);
        assert!(draft.read(cx).focus_handle(cx).is_focused(window));
        assert_eq!(
            view.history.document().blocks[0].text,
            "Saved snapshot plus later edits"
        );
    });
    assert_eq!(storage::load_project(&path).unwrap(), original);
    cx.update(|window, cx| draft.update(cx, |draft, cx| draft.replace_all("", window, cx)));
    drop(lock);

    wait_for_file_idle(&workspace, &mut cx);
    assert_eq!(
        storage::load_project(&path).unwrap().blocks[0].text,
        "Saved snapshot"
    );
    cx.update(|window, cx| {
        let view = workspace.read(cx);
        assert_eq!(*view.history.document(), original);
        assert_eq!(
            view.projects.status(view.history.document()),
            "Unsaved changes"
        );
        assert_eq!(view.draft, draft);
        assert!(draft.read(cx).focus_handle(cx).is_focused(window));
    });
    app.background_executor
        .advance_clock(Duration::from_secs(1));
    wait_for(&workspace, &mut cx, |view| {
        view.projects
            .status(view.history.document())
            .contains("Recovery draft saved")
    });
    let recovery = storage::RecoveryStore::open(data.path()).unwrap();
    let (entries, warnings) = recovery.list_recoveries().unwrap();
    assert!(warnings.is_empty());
    assert_eq!(entries.len(), 1);
    let (recovered, location) = recovery.load_recovery(entries[0].id).unwrap();
    assert_eq!(recovered.blocks[0].text, "");
    assert_eq!(location, Some(path.canonicalize().unwrap()));
}

#[gpui::test]
fn structured_changes_undo_redo_and_reopen_from_a_named_project(app: &mut TestAppContext) {
    app.background_executor.allow_parking();
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let before = cx.update(|_, cx| workspace.read(cx).history.document().clone());
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.add_block(BlockKind::Equation, window, cx)
        })
    });
    cx.update(|window, cx| {
        let draft = workspace.read(cx).draft.clone();
        draft.update(cx, |draft, cx| draft.replace_all(r"x^2 + 1", window, cx));
    });
    let after = cx.update(|_, cx| workspace.read(cx).history.document().clone());
    assert_eq!(after.blocks[1].text, r"x^2 + 1");
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.history_step(false, window, cx);
            assert!(view.history.document().blocks[1].text.is_empty());
            view.history_step(false, window, cx);
            assert_eq!(*view.history.document(), before);
            view.history_step(true, window, cx);
            view.history_step(true, window, cx);
            assert_eq!(*view.history.document(), after);
            view.save_document(false, window, cx);
        })
    });
    assert!(app.did_prompt_for_new_path());
    let path = data.path().join("Round Trip.lus");
    app.simulate_new_path_selection(|_| Some(data.path().join("Round Trip")));
    wait_for_file_idle(&workspace, &mut cx);
    assert_eq!(storage::load_project(&path).unwrap(), after);
    cx.update(|window, cx| workspace.update(cx, |view, cx| view.close_project_window(window, cx)));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.run_until_parked();
        if app.update(|cx| cx.windows().is_empty()) {
            break;
        }
        assert!(Instant::now() < deadline, "close did not complete");
        thread::sleep(Duration::from_millis(10));
    }

    let (reopened, mut cx) = open_workspace(app, px(1200.), data.path());
    cx.update(|window, cx| reopened.update(cx, |view, cx| view.open_project(window, cx)));
    assert!(app.did_prompt_for_paths());
    app.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
    wait_for_file_idle(&reopened, &mut cx);
    cx.update(|_, cx| {
        let view = reopened.read(cx);
        assert_eq!(*view.history.document(), after);
        assert_eq!(view.projects.path.as_deref(), Some(path.as_path()));
        assert!(!view.projects.is_dirty(view.history.document()));
        assert!(view.frame.is_none());
        assert!(!view.trusted);
    });
}

#[gpui::test]
fn legacy_extension_opens_and_saves_in_place_but_save_as_writes_lus(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let legacy = data.path().join("Legacy.lustrine");
    let original = Document::new();
    storage::save_project(&legacy, &original, false).unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());

    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.open_recent(legacy.clone(), window, cx))
    });
    wait_for_file_idle(&workspace, &mut cx);
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert_eq!(*view.history.document(), original);
            assert!(view.edit(|document| document.title = "Saved in place".into(), cx));
            view.save_document(false, window, cx);
        })
    });
    wait_for_file_idle(&workspace, &mut cx);
    let saved = storage::load_project(&legacy).unwrap();
    assert_eq!(saved.title, "Saved in place");
    assert!(!data.path().join("Legacy.lus").exists());

    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert!(view.edit(|document| document.title = "Saved as a copy".into(), cx));
            view.save_document(true, window, cx);
        })
    });
    assert!(app.did_prompt_for_new_path());
    app.simulate_new_path_selection(|_| Some(data.path().join("Copy.LUSTRINE")));
    wait_for_file_idle(&workspace, &mut cx);
    assert_eq!(storage::load_project(&legacy).unwrap(), saved);
    assert_eq!(
        storage::load_project(&data.path().join("Copy.lus"))
            .unwrap()
            .title,
        "Saved as a copy"
    );
    assert!(!data.path().join("Copy.LUSTRINE.lus").exists());
}

#[gpui::test]
fn late_preview_frames_cannot_cross_document_switches(app: &mut TestAppContext) {
    app.background_executor.allow_parking();
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let first = Document::new();
    let second = Document::new();
    let first_path = data.path().join("First.lustrine");
    let second_path = data.path().join("Second.lustrine");
    storage::save_project(&first_path, &first, false).unwrap();
    storage::save_project(&second_path, &second, false).unwrap();
    let old_session = cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            let session = view.session;
            assert!(view.receive_for(session, frame_update(), window, cx));
            assert!(view.frame.is_some());
            view.open_recent(first_path.clone(), window, cx);
            session
        })
    });
    wait_for_file_idle(&workspace, &mut cx);
    let first_session = cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert_eq!(view.history.document().id, first.id);
            assert!(!view.receive_for(old_session, frame_update(), window, cx));
            assert!(view.frame.is_none());
            let session = view.session;
            view.open_recent(second_path.clone(), window, cx);
            session
        })
    });
    wait_for_file_idle(&workspace, &mut cx);
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert_eq!(view.history.document().id, second.id);
            assert_eq!(view.source_revision, 0);
            assert!(view.target == EditTarget::Block(second.blocks[0].id));
            assert!(!view.receive_for(first_session, frame_update(), window, cx));
            assert!(view.frame.is_none());
        })
    });
}

#[gpui::test]
#[ignore = "requires provisioned LuaLaTeX for PDF export"]
fn real_structured_workspace_exports_latex_and_pdf(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let source = cx.update(|_, cx| workspace.read(cx).history.document().generate().source);
    let tex = data.path().join("Sample.tex");
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.export_document(false, window, cx))
    });
    wait_for_export_picker(app);
    app.simulate_new_path_selection(|_| Some(tex.clone()));
    wait_for(&workspace, &mut cx, |view| view.projects.notice.is_some());
    assert_eq!(std::fs::read_to_string(&tex).unwrap(), source);

    cx.update(|window, cx| workspace.update(cx, |view, cx| view.export_document(true, window, cx)));
    assert!(app.has_pending_prompt());
    app.simulate_prompt_answer("Cancel");
    wait_for_file_idle(&workspace, &mut cx);
    assert!(!app.did_prompt_for_new_path());

    cx.update(|window, cx| workspace.update(cx, |view, cx| view.export_document(true, window, cx)));
    app.simulate_prompt_answer("Export PDF");
    wait_for_export_picker(app);
    let pdf = data.path().join("Sample.pdf");
    app.simulate_new_path_selection(|_| Some(pdf.clone()));
    wait_for_timeout(&workspace, &mut cx, Duration::from_secs(55), |view| {
        view.projects.notice.is_some()
    });
    let bytes = std::fs::read(&pdf).unwrap_or_else(|error| {
        panic!(
            "no PDF: {error}; {:?}",
            cx.update(|_, cx| workspace.read(cx).projects.notice.clone())
        )
    });
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(bytes.ends_with(b"%%EOF\n"));
    assert!(
        cx.update(|_, cx| workspace.read(cx).frame.is_none()),
        "export did not need live preview"
    );
}

fn wait_for_export_picker(app: &TestAppContext) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !app.did_prompt_for_new_path() {
        app.run_until_parked();
        assert!(
            Instant::now() < deadline,
            "export did not open a save picker"
        );
    }
}

fn frame_update() -> Update {
    Update::Frame(Frame {
        revision: 0,
        pages: Arc::from([]),
        timing: Timing::Layout {
            wall_ms: 0,
            converged: true,
        },
    })
}

fn wait_for_file_idle(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    wait_for(workspace, cx, |view| !view.projects.file_action_pending());
}

fn wait_for(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    ready: impl Fn(&Workspace) -> bool,
) {
    wait_for_timeout(workspace, cx, Duration::from_secs(5), ready);
}

fn wait_for_timeout(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    timeout: Duration,
    ready: impl Fn(&Workspace) -> bool,
) {
    let deadline = Instant::now() + timeout;
    loop {
        cx.run_until_parked();
        let (ready, notice) = cx.update(|_, cx| {
            let view = workspace.read(cx);
            (ready(view), view.projects.notice.clone())
        });
        if ready {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "file operation did not complete: {notice:?}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn drag_divider(cx: &mut VisualTestContext, from: f32, delta: f32) {
    let preview = bounds(cx, "preview-pane");
    let boundary = preview.left();
    let y = preview.center().y;
    let start = point(boundary + px(from), y);
    let end = point(boundary + px(delta), y);
    let modifiers = Modifiers::default();
    cx.simulate_mouse_down(start, MouseButton::Left, modifiers);
    cx.simulate_mouse_move(
        point(boundary + px(10. * delta.signum()), y),
        MouseButton::Left,
        modifiers,
    );
    cx.simulate_mouse_move(end, MouseButton::Left, modifiers);
    cx.simulate_mouse_up(end, MouseButton::Left, modifiers);
}
