use std::{
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use gpui::{
    AppContext as _, Bounds, Entity, Focusable as _, Modifiers, MouseButton, MouseDownEvent,
    Pixels, TestAppContext, VisualTestContext, WindowBounds, WindowOptions, point, px, size,
};

use super::{EditTarget, InstalledCatalog, Projects, Screen, Workspace};
use crate::{
    document::{
        Block, BlockKind, Document, FontSize, Length, Mark, Orientation, PageMargins, PaperSize,
        Template, TextStyle,
    },
    engine::{LocateQuery, Located},
    preview::{Drawing, Frame, PreparedPage, Timing, Update},
    storage,
};

fn open_workspace(
    cx: &TestAppContext,
    width: Pixels,
    root: &Path,
) -> (Entity<Workspace>, VisualTestContext) {
    open_workspace_at(cx, width, root, Screen::Editing)
}

fn open_workspace_at(
    cx: &TestAppContext,
    width: Pixels,
    root: &Path,
    screen: Screen,
) -> (Entity<Workspace>, VisualTestContext) {
    cx.background_executor.allow_parking();
    let (window, workspace) = cx.update(|cx| {
        gpui_kit::init(cx);
        Workspace::bind_section_history_keys(cx);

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
                    Workspace::build(
                        Projects::in_directory(root.to_path_buf()),
                        InstalledCatalog::default(),
                        screen,
                        window,
                        cx,
                    )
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
fn launcher_opens_without_a_document_and_resumes_a_new_draft(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace_at(app, px(860.), data.path(), Screen::Launcher);
    wait_for(&workspace, &mut cx, |view| view.projects.lists_loaded);
    for id in [
        "launcher-empty",
        "launcher-new",
        "launcher-open",
        "launcher-import",
    ] {
        assert!(bounds(&mut cx, id).size.width > px(0.));
    }
    assert!(cx.debug_bounds("editor-pane").is_none());
    assert!(!app.has_pending_prompt());
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert!(view.flight.borrow().is_none());
            view.save_document(false, window, cx);
            view.export_document(true, window, cx);
        });
    });
    assert!(!app.did_prompt_for_new_path());
    assert!(!app.has_pending_prompt());

    for id in ["launcher-open", "launcher-import"] {
        click(&mut cx, id);
        assert!(app.did_prompt_for_paths());
        app.simulate_path_prompt_response(|_| None);
        wait_for_file_idle(&workspace, &mut cx);
        assert!(cx.debug_bounds("editor-pane").is_none());
    }

    click(&mut cx, "launcher-new");
    wait_for_file_idle(&workspace, &mut cx);
    assert!(cx.debug_bounds("project-launcher").is_none());
    assert!(!app.has_pending_prompt());
    let original_editor = cx.update(|window, cx| {
        let view = workspace.read(cx);
        let editor = view.source_editor();
        assert!(editor.read(cx).focus_handle(cx).is_focused(window));
        editor.clone()
    });
    cx.simulate_input("Still writing");
    browse_projects(&mut cx);
    assert!(cx.debug_bounds("editor-pane").is_none());
    click(&mut cx, "resume-project");
    cx.simulate_input(" a draft");
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.source_editor(), &original_editor);
        assert_eq!(
            view.history.document().section_source(None).as_deref(),
            Some("Still writing a draft")
        );
        assert!(view.projects.path.is_none());
    });
}

#[gpui::test]
fn launcher_history_sections_limit_and_collapse_independently(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let store = storage::Store::open(data.path()).unwrap();
    let recovery = storage::RecoveryStore::open(data.path()).unwrap();
    for index in 0..7 {
        let path = data.path().join(format!("Paper {index}.lus"));
        let document = Document::new();
        storage::save_project(&path, &document, false).unwrap();
        store.record_recent(&path, &document).unwrap();
        if index < 6 {
            recovery.write_recovery(&document, Some(&path), 1).unwrap();
        }
    }

    let (workspace, mut cx) = open_workspace_at(app, px(1200.), data.path(), Screen::Launcher);
    cx.simulate_resize(size(px(1200.), px(1200.)));
    wait_for(&workspace, &mut cx, |view| view.projects.lists_loaded);
    let recents = "launcher-recents-toggle";
    let recovery = "launcher-recovery-toggle";
    assert!(bounds(&mut cx, recents).bottom() < bounds(&mut cx, recovery).top());
    for id in ["recent-0", "recent-4", "recover-0", "recover-4"] {
        assert!(cx.debug_bounds(id).is_some());
    }
    assert!(cx.debug_bounds("recent-5").is_none());
    assert!(cx.debug_bounds("recover-5").is_none());

    click(&mut cx, "launcher-recents-more");
    assert!(cx.debug_bounds("recent-6").is_some());
    assert!(cx.debug_bounds("recover-5").is_none());
    click(&mut cx, recents);
    assert!(cx.debug_bounds("recent-0").is_none());
    assert!(cx.debug_bounds("launcher-recents-more").is_none());
    assert!(cx.debug_bounds("recover-4").is_some());
    click(&mut cx, recents);
    assert!(cx.debug_bounds("recent-6").is_some());
    click(&mut cx, "launcher-recents-more");
    assert!(cx.debug_bounds("recent-5").is_none());

    click(&mut cx, "launcher-recovery-more");
    assert!(cx.debug_bounds("recover-5").is_some());
    assert!(cx.debug_bounds("recent-5").is_none());
    click(&mut cx, recovery);
    assert!(cx.debug_bounds("recover-0").is_none());
    assert!(cx.debug_bounds("launcher-recovery-more").is_none());
    assert!(cx.debug_bounds("recent-4").is_some());
    click(&mut cx, recovery);
    assert!(cx.debug_bounds("recover-5").is_some());
    click(&mut cx, "launcher-recovery-more");
    assert!(cx.debug_bounds("recover-5").is_none());
}

#[gpui::test]
fn launcher_opens_recent_and_recovered_projects_without_changing_original(
    app: &mut TestAppContext,
) {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("Paper.lus");
    let original = Document::new();
    storage::save_project(&path, &original, false).unwrap();
    storage::Store::open(data.path())
        .unwrap()
        .record_recent(&path, &original)
        .unwrap();
    let mut draft = original.clone();
    draft.blocks[0].text = "Recovered notes".into();
    let recovery = storage::RecoveryStore::open(data.path()).unwrap();
    recovery.write_recovery(&draft, Some(&path), 1).unwrap();

    let (workspace, mut cx) = open_workspace_at(app, px(860.), data.path(), Screen::Launcher);
    wait_for(&workspace, &mut cx, |view| view.projects.lists_loaded);
    assert!(cx.debug_bounds("launcher-recents-more").is_none());
    assert!(cx.debug_bounds("launcher-recovery-more").is_none());
    open_section_menu(&mut cx, "recent-0");
    cx.simulate_keystrokes("down down enter");
    assert_eq!(
        app.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        path.to_str()
    );
    assert!(cx.debug_bounds("project-launcher").is_some());
    click(&mut cx, "recent-0");
    wait_for_file_idle(&workspace, &mut cx);
    stop_automatic_preview(app, &workspace, &mut cx);
    cx.update(|_, cx| assert_eq!(workspace.read(cx).history.document(), &original));
    browse_projects(&mut cx);
    click(&mut cx, "recover-0");
    wait_for_file_idle(&workspace, &mut cx);
    decline_preview(app, &workspace, &mut cx);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(view.projects.path.is_none());
        assert_ne!(view.history.document().id, original.id);
        assert_eq!(
            view.history.document().section_source(None).as_deref(),
            Some("Recovered notes")
        );
    });
    assert_eq!(storage::load_project(&path).unwrap(), original);
}

#[gpui::test]
#[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
fn launcher_sample_renders_two_pages_and_follows_edits(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace_at(app, px(1200.), data.path(), Screen::Launcher);
    click(&mut cx, "launcher-sample");
    wait_for_file_idle(&workspace, &mut cx);
    assert!(!app.has_pending_prompt());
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
        let editor = workspace.read(cx).source_editor().clone();
        let value = editor.read(cx).value().to_string();
        let start = value.find("careful").expect("sample contains careful");
        editor.update(cx, |editor, cx| {
            editor.set_selected_range(start..start + "careful".len(), cx);
            editor.replace("precise", window, cx);
        });
    });
    wait_for_frame(&workspace, &mut cx, 1);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(
            view.history
                .document()
                .section_source(None)
                .unwrap()
                .contains("precise")
        );
        assert!(
            view.frame
                .as_ref()
                .unwrap()
                .pages
                .iter()
                .all(|page| matches!(page.drawing, crate::preview::Drawing::Native(_)))
        );
    });
    cx.update(|window, cx| {
        let editor = workspace.read(cx).source_editor().clone();
        let value = editor.read(cx).value().to_string();
        let start = value.find("precise").unwrap();
        editor.update(cx, |input, cx| {
            input.set_selected_range(start..start + "precise".len(), cx);
            input.replace(r"\textbf{precise}", window, cx);
        });
    });
    wait_for_frame(&workspace, &mut cx, 2);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(
            view.history
                .document()
                .section_source(None)
                .unwrap()
                .contains(r"\textbf{precise}")
        );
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

#[gpui::test]
#[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
fn live_preview_uses_custom_document_settings(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace_at(app, px(1200.), data.path(), Screen::Launcher);
    click(&mut cx, "launcher-sample");
    wait_for_file_idle(&workspace, &mut cx);
    wait_for_frame(&workspace, &mut cx, 0);
    let tab = bounds(&mut cx, "settings-tab");
    cx.simulate_click(tab.center(), Modifiers::default());
    for id in ["paper-size", "page-orientation"] {
        let selector = bounds(&mut cx, id);
        cx.simulate_click(selector.center(), Modifiers::default());
        cx.simulate_keystrokes("down down enter");
    }
    let body_size = bounds(&mut cx, "font-size");
    cx.simulate_click(body_size.center(), Modifiers::default());
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    cx.simulate_input("13.5");
    cx.simulate_keystrokes("enter");
    wait_for_frame(&workspace, &mut cx, 3);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        let page = &view.frame.as_ref().unwrap().pages[0];
        assert!(matches!(page.drawing, crate::preview::Drawing::Native(_)));
        let (width, height) = page.size;
        assert!((width - 297. * 96. / 25.4).abs() < 0.1, "width: {width}");
        assert!((height - 210. * 96. / 25.4).abs() < 0.1, "height: {height}");
    });
    click(&mut cx, "editor-tab");
    click(&mut cx, "typeset-control");
}

#[gpui::test]
#[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
fn opening_a_recent_project_renders_without_confirmation(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("Preview.lus");
    let document = Document::example();
    storage::save_project(&path, &document, false).unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());

    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.open_recent(path, window, cx));
    });
    wait_for_file_idle(&workspace, &mut cx);
    assert!(!app.has_pending_prompt());
    wait_for_frame(&workspace, &mut cx, 0);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().id, document.id);
        assert!(view.trusted);
        assert_eq!(view.frame.as_ref().unwrap().pages.len(), 2);
    });
    let button = bounds(&mut cx, "typeset-control");
    cx.simulate_click(button.center(), Modifiers::default());
}

#[gpui::test]
#[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
fn new_project_starts_preview_without_confirmation(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let old_id = cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            let id = view.history.document().id;
            view.new_project(window, cx);
            id
        })
    });
    wait_for_file_idle(&workspace, &mut cx);
    assert!(!app.has_pending_prompt());
    wait_for_frame(&workspace, &mut cx, 0);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_ne!(view.history.document().id, old_id);
        assert_eq!(
            view.history.document().section_source(None).as_deref(),
            Some("")
        );
        assert!(view.trusted);
        assert_eq!(view.frame.as_ref().unwrap().pages.len(), 1);
    });
    focus_body(&mut cx);
    cx.simulate_input("First line of the new project.");
    wait_for_frame(&workspace, &mut cx, 1);
    let button = bounds(&mut cx, "typeset-control");
    cx.simulate_click(button.center(), Modifiers::default());
}

#[gpui::test]
#[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
fn new_section_tracks_typing_in_its_first_paragraph(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    cx.update(|window, cx| workspace.update(cx, |view, cx| view.new_project(window, cx)));
    wait_for_file_idle(&workspace, &mut cx);
    wait_for_frame(&workspace, &mut cx, 0);
    let add = bounds(&mut cx, "add-section-child");
    cx.simulate_click(add.center(), Modifiers::default());
    cx.run_until_parked();
    cx.simulate_input("New section");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let section_revision = cx.update(|_, cx| workspace.read(cx).source_revision);
    wait_for_frame(&workspace, &mut cx, section_revision);
    let prefix = "Now we're doing";
    let sentence = "Now we're doing something that actually works.";
    let started = Instant::now();
    let mut first_live = None;
    let mut latest_live = 0;
    for (index, c) in sentence.chars().enumerate() {
        cx.simulate_input(c.encode_utf8(&mut [0; 4]));
        // Resume typing while a pass started during the pause can still be in flight.
        let delay = if index + 1 == prefix.len() { 600 } else { 95 };
        let deadline = Instant::now() + Duration::from_millis(delay);
        while Instant::now() < deadline {
            cx.run_until_parked();
            cx.update(|_, cx| {
                if let Some(frame) = workspace.read(cx).frame.as_ref()
                    && frame.revision > section_revision
                    && matches!(frame.timing, Timing::Paragraph { .. })
                {
                    first_live.get_or_insert((index + 1, started.elapsed()));
                    latest_live = latest_live.max(frame.revision - section_revision);
                }
            });
            thread::sleep(Duration::from_millis(5));
        }
    }
    eprintln!(
        "section typing: first live at {first_live:?} (character, elapsed), live through {latest_live}/{} characters",
        sentence.len()
    );
    assert!(
        latest_live >= sentence.len() as u64 - 2,
        "preview stopped following the sentence before typing finished"
    );
    wait_for_frame(
        &workspace,
        &mut cx,
        section_revision + sentence.len() as u64,
    );
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        let text = view
            .history
            .document()
            .section_source(view.selected_section())
            .unwrap();
        assert_eq!(text, sentence);
    });
    let button = bounds(&mut cx, "typeset-control");
    cx.simulate_click(button.center(), Modifiers::default());
}

fn wait_for_frame(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, revision: u64) {
    wait_for_preview_frame(workspace, cx, revision, |_| true);
}

fn wait_for_preview_frame(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    revision: u64,
    matches: impl Fn(&Frame) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(40);
    loop {
        cx.run_until_parked();
        let (ready, status) = cx.update(|_, cx| {
            let workspace = workspace.read(cx);
            (
                workspace
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.revision >= revision && matches(frame)),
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

fn browse_projects(cx: &mut VisualTestContext) {
    click(cx, "project-actions");
    cx.simulate_keystrokes("down enter");
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let target = bounds(cx, selector);
    cx.simulate_click(target.center(), Modifiers::default());
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing rendered bounds for {selector}"))
}

fn make_blank_project(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            // Supply a blank editor fixture without spawning a real engine worker.
            view.replace_document(Document::new(), window, cx);
        });
    });
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert!(document.title.is_empty());
        assert_eq!(document.blocks.len(), 1);
        assert_eq!(document.blocks[0].kind, BlockKind::Paragraph);
        assert!(document.blocks[0].text.is_empty());
        assert_eq!(document.section_source(None), Some(String::new()));
    });
}

fn focus_body(cx: &mut VisualTestContext) {
    let document = bounds(cx, "current-document");
    cx.simulate_click(document.center(), Modifiers::default());
}

fn primary_key(key: &str) -> String {
    format!(
        "{}-{key}",
        if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        }
    )
}

fn redo_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-shift-z"
    } else {
        "ctrl-y"
    }
}

#[gpui::test]
fn latex_completion_refines_accepts_and_undoes_in_the_source_editor(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input("🦀 ");
    cx.simulate_input(r"\tex");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let menu = workspace
            .read(cx)
            .source_editor()
            .read(cx)
            .completion_menu_state();
        assert!(menu.open);
        assert_eq!(menu.items[0].label, r"\text");
        assert_eq!(menu.items[1].label, r"\textbf");
    });
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();

    let assert_source = |cx: &mut VisualTestContext, expected: &str, caret: &str| {
        cx.update(|_, cx| {
            let view = workspace.read(cx);
            let editor = view.source_editor().read(cx);
            assert_eq!(editor.value().as_ref(), expected);
            assert_eq!(
                view.history.document().section_source(None).as_deref(),
                Some(expected)
            );
            assert_eq!(editor.cursor(), caret.len());
            assert!(!editor.completion_menu_state().open);
        });
    };
    assert_source(&mut cx, r"🦀 \textbf{}", r"🦀 \textbf{");
    cx.simulate_keystrokes(&primary_key("z"));
    cx.run_until_parked();
    assert_source(&mut cx, r"🦀 \tex", r"🦀 \tex");
    cx.simulate_keystrokes(redo_key());
    cx.run_until_parked();
    assert_source(&mut cx, r"🦀 \textbf{}", r"🦀 \textbf{");
}

#[gpui::test]
fn latex_completion_refreshes_after_backspace_only_while_open(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);

    let assert_completion = |cx: &mut VisualTestContext, prefix: &str, suggestion: Option<&str>| {
        cx.update(|_, cx| {
            let view = workspace.read(cx);
            let editor = view.source_editor().read(cx);
            assert_eq!(editor.value().as_ref(), prefix);
            assert_eq!(editor.cursor(), prefix.len());
            assert_eq!(
                view.history.document().section_source(None).as_deref(),
                Some(prefix)
            );
            let menu = editor.completion_menu_state();
            assert_eq!(menu.open, suggestion.is_some(), "after typing {prefix:?}");
            if let Some(suggestion) = suggestion {
                assert!(menu.items.iter().any(|item| item.label == suggestion));
                assert!(menu.items.iter().all(|item| item.label.starts_with(prefix)));
            }
        });
    };

    cx.simulate_input(r"\textb");
    assert_completion(&mut cx, r"\textb", Some(r"\textbf"));
    for (prefix, suggestion) in [
        (r"\text", Some(r"\textbf")),
        (r"\tex", Some(r"\text")),
        (r"\te", Some(r"\text")),
        (r"\t", Some(r"\theta")),
        ("\\", Some(r"\frac")),
        ("", None),
    ] {
        cx.simulate_keystrokes("backspace");
        assert_completion(&mut cx, prefix, suggestion);
    }

    cx.simulate_input(r"\tex");
    assert_completion(&mut cx, r"\tex", Some(r"\text"));
    cx.simulate_keystrokes("escape backspace");
    assert_completion(&mut cx, r"\te", None);
    cx.simulate_keystrokes(&primary_key("z"));
    assert_completion(&mut cx, r"\tex", None);
}

#[gpui::test]
fn latex_completion_inserts_environment_braces_and_block_with_undo(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    let assert_source =
        |cx: &mut VisualTestContext, expected: &str, caret: &str, first_item: Option<&str>| {
            cx.update(|_, cx| {
                let view = workspace.read(cx);
                let editor = view.source_editor().read(cx);
                assert_eq!(editor.value().as_ref(), expected);
                assert_eq!(
                    view.history.document().section_source(None).as_deref(),
                    Some(expected)
                );
                assert_eq!(editor.cursor(), caret.len());
                let menu = editor.completion_menu_state();
                assert_eq!(menu.open, first_item.is_some());
                if let Some(first_item) = first_item {
                    assert_eq!(menu.items[0].label, first_item);
                }
            });
        };
    cx.simulate_input(r"🦀 \beg");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_source(&mut cx, r"🦀 \begin{}", r"🦀 \begin{", Some("equation"));

    cx.simulate_input("al");
    cx.run_until_parked();
    assert_source(&mut cx, r"🦀 \begin{al}", r"🦀 \begin{al", Some("align"));
    cx.simulate_keystrokes("down tab");
    cx.run_until_parked();
    let block = "🦀 \\begin{align*}\n    \n\\end{align*}";
    let body = "🦀 \\begin{align*}\n    ";
    assert_source(&mut cx, block, body, None);

    cx.simulate_keystrokes(&primary_key("z"));
    assert_source(&mut cx, r"🦀 \begin{al}", r"🦀 \begin{al", None);
    cx.simulate_keystrokes(redo_key());
    assert_source(&mut cx, block, body, None);

    cx.simulate_input(r"\fr");
    assert_source(
        &mut cx,
        "🦀 \\begin{align*}\n    \\fr\n\\end{align*}",
        "🦀 \\begin{align*}\n    \\fr",
        Some(r"\frac"),
    );
    cx.simulate_keystrokes("escape");
    assert_source(
        &mut cx,
        "🦀 \\begin{align*}\n    \\fr\n\\end{align*}",
        "🦀 \\begin{align*}\n    \\fr",
        None,
    );
}

#[gpui::test]
fn latex_completion_opens_environment_choices_for_end(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input(r"\en");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let editor = workspace.read(cx).source_editor().read(cx);
        assert_eq!(editor.value().as_ref(), r"\end{}");
        assert_eq!(editor.cursor(), r"\end{".len());
        assert!(editor.completion_menu_state().open);
    });
    cx.simulate_input("eq");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let editor = workspace.read(cx).source_editor().read(cx);
        assert_eq!(editor.value().as_ref(), r"\end{equation}");
        assert_eq!(editor.cursor(), r"\end{equation}".len());
        assert!(!editor.completion_menu_state().open);
    });
}

#[gpui::test]
fn latex_completion_renames_an_existing_environment_in_one_undo_step(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    for (before, body, after) in [
        (
            "\\begin{description}\n  \\begin{",
            "}\n    % \\end{equation}\n    \\begin{aligned}x &= y\\end{aligned}\n  \\end{",
            "}\n\\end{description}",
        ),
        ("🦀 \\begin{", "} 🧪 x = y \\end{", "} suffix"),
    ] {
        make_blank_project(&workspace, &mut cx);
        focus_body(&mut cx);
        let source = format!("{before}equation{body}equation{after}");
        cx.update(|window, cx| {
            let editor = workspace.read(cx).source_editor().clone();
            editor.update(cx, |input, cx| {
                input.replace_all(source, window, cx);
                input.set_selected_range(before.len()..before.len() + "equation".len(), cx);
            });
        });
        cx.simulate_keystrokes("backspace");
        cx.simulate_input("des");
        cx.run_until_parked();
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();

        let assert_source = |cx: &mut VisualTestContext, expected: &str, caret: usize| {
            cx.update(|_, cx| {
                let view = workspace.read(cx);
                let editor = view.source_editor().read(cx);
                assert_eq!(editor.value().as_ref(), expected);
                assert_eq!(
                    view.history.document().section_source(None).as_deref(),
                    Some(expected)
                );
                assert_eq!(editor.cursor(), caret);
                assert!(!editor.completion_menu_state().open);
            });
        };
        let renamed = format!("{before}description{body}description{after}");
        let caret = before.len() + "description}".len();
        assert_source(&mut cx, &renamed, caret);
        cx.simulate_keystrokes(&primary_key("z"));
        assert_source(
            &mut cx,
            &format!("{before}des{body}equation{after}"),
            before.len() + 3,
        );
        cx.simulate_keystrokes(redo_key());
        assert_source(&mut cx, &renamed, caret);
    }
}

#[gpui::test]
fn latex_completion_tracks_preamble_and_other_sections_without_preview(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let mut document = Document::new();
    document.preamble = r"\NewDocumentCommand{\myProjectFormat}{m}{#1}".into();
    document.replace_section_source(None, r"\newenvironment{my-sample2}{}{}".into());
    let mut heading = Block::new(BlockKind::Heading);
    heading.text = "Body".into();
    let section = heading.id;
    document
        .blocks
        .extend([heading, Block::new(BlockKind::Paragraph)]);
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.replace_document(document, window, cx);
            view.select_section(Some(section), true, window, cx);
        });
    });
    cx.simulate_input(r"\myProjectF");
    app.background_executor
        .advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    cx.simulate_keystrokes("tab");
    cx.simulate_input(r" \begin{my-sample");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(
            view.source_editor().read(cx).value().as_ref(),
            "\\myProjectFormat \\begin{my-sample2}\n    \n\\end{my-sample2}"
        );
        assert!(!view.trusted);
        assert!(view.flight.borrow().is_none());
    });

    cx.update(|_, cx| {
        workspace.update(cx, |view, cx| {
            assert!(view.edit(|document| document.preamble.clear(), cx));
        });
    });
    app.background_executor
        .advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    cx.simulate_input(r" \myProjectF");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(!view.source_editor().read(cx).completion_menu_state().open);
    });
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input(r"\begin{my-sample");
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(
            !workspace
                .read(cx)
                .source_editor()
                .read(cx)
                .completion_menu_state()
                .open
        );
    });
}

#[gpui::test]
fn latex_completion_does_not_rewrap_the_source(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    // Give the fixture just enough width to fit before showing the menu.
    drag_divider(&mut cx, "preview-pane", -2., 70.);
    focus_body(&mut cx);
    let source = cx.update(|_, cx| workspace.read(cx).source_editor().clone());
    let text = r"This sentence ends with the LaTeX command prefix \tex";
    cx.update(|window, cx| {
        source.update(cx, |editor, cx| {
            editor.set_value(text, window, cx);
            editor.set_selected_range(text.len()..text.len(), cx);
        });
    });
    let layout = |cx: &mut VisualTestContext, menu_open| {
        cx.run_until_parked();
        cx.update(|_, cx| {
            let editor = source.read(cx);
            assert_eq!(editor.value().as_ref(), text);
            assert_eq!(editor.cursor(), text.len());
            assert_eq!(editor.completion_menu_state().open, menu_open);
            assert_eq!(editor.lsp().completion_menu.max_width, px(440.));
            (
                editor.display_map().wrap_row_count(),
                editor.cursor_layout().expect("laid-out caret").0.origin,
                editor.text_bounds().expect("laid-out editor"),
            )
        })
    };
    let closed = layout(&mut cx, false);
    assert_eq!(closed.0, 1, "the fixture should fit on a single row");

    cx.update(|window, cx| {
        source.update(cx, |editor, cx| editor.show_completions(window, cx));
    });
    let open = layout(&mut cx, true);
    cx.simulate_keystrokes("escape");
    assert_eq!(layout(&mut cx, false), closed, "after dismissal");
    assert_eq!(open, closed, "the completion menu must not reflow the text");
}

#[gpui::test]
fn latex_completion_closes_when_leaving_the_source_editor(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input(r"\fr");
    cx.run_until_parked();
    let source = cx.update(|_, cx| workspace.read(cx).source_editor().clone());
    cx.update(|_, cx| assert!(source.read(cx).completion_menu_state().open));

    click(&mut cx, "rename-section");
    cx.simulate_input(r"\al");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(!source.read(cx).completion_menu_state().open);
        assert_eq!(view.history.document().title, r"\al");
        assert_eq!(source.read(cx).value().as_ref(), r"\fr");
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(source.read(cx).focus_handle(cx).is_focused(window));
        assert!(!source.read(cx).completion_menu_state().open);
    });
}

#[gpui::test]
fn project_details_and_section_rename_keep_source_context(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(860.), data.path());
    click(&mut cx, "outline-heading-4");
    let (section, editor) = cx.update(|_, cx| {
        let view = workspace.read(cx);
        (
            view.selected_section().unwrap(),
            view.source_editor().clone(),
        )
    });
    click(&mut cx, "project-actions");
    cx.simulate_keystrokes("down down down enter");
    assert!(cx.debug_bounds("section-cite").is_none());
    cx.simulate_input("Ada Lovelace");
    click(&mut cx, "section-details");
    cx.update(|window, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().author, "Ada Lovelace");
        assert_eq!(view.selected_section(), Some(section));
        assert_eq!(view.source_editor(), &editor);
        assert!(editor.focus_handle(cx).is_focused(window));
    });
    let title = bounds(&mut cx, "rename-section");
    let source = bounds(&mut cx, "section-source");
    click(&mut cx, "rename-section");
    assert_eq!(bounds(&mut cx, "section-name"), title);
    assert_eq!(bounds(&mut cx, "section-source"), source);
    assert!(cx.debug_bounds("rename-section").is_none());
    cx.simulate_input("Revised section");
    cx.simulate_keystrokes("enter");
    assert!(cx.debug_bounds("rename-section").is_some());
    cx.update(|window, cx| {
        let view = workspace.read(cx);
        assert_eq!(
            view.section_name_input().read(cx).value(),
            "Revised section"
        );
        assert!(editor.focus_handle(cx).is_focused(window));
    });
}

#[gpui::test]
fn preview_context_menu_preserves_pdf_export_trust(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(860.), data.path());
    open_section_menu(&mut cx, "preview-pane");
    cx.simulate_keystrokes("down down enter");
    assert!(app.has_pending_prompt());
    app.simulate_prompt_answer("Cancel");
    wait_for_file_idle(&workspace, &mut cx);
    assert!(!app.did_prompt_for_new_path());
}

#[gpui::test]
fn preview_footer_indicates_compilation_until_the_current_frame_is_ready(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(860.), data.path());
    assert!(cx.debug_bounds("preview-compiling").is_none());

    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            // A resumed session must show progress even if it is still displaying
            // the previous session's frame at the same document revision.
            view.receive(frame_update(), window);
            let (source, _) = tokio::sync::watch::channel(view.source());
            let (locate, _) = tokio::sync::mpsc::channel(1);
            let (_, done) = tokio::sync::oneshot::channel();
            view.flight.replace(Some(super::Compilation {
                awaiting_frame: true,
                source,
                locate,
                done,
                bundle: None,
            }));
            assert_eq!(view.preview_status(), "Compiling…");
            cx.notify();
        });
    });
    assert!(cx.debug_bounds("preview-compiling").is_some());

    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.receive(frame_update(), window);
            assert_eq!(view.preview_status(), "0 pages");
            cx.notify();
        });
    });
    assert!(cx.debug_bounds("preview-compiling").is_none());

    cx.update(|_, cx| workspace.update(cx, |view, cx| view.document_changed(cx)));
    assert!(cx.debug_bounds("preview-compiling").is_some());
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.receive(
                Update::Status {
                    revision: view.source_revision,
                    message: "Typesetting failed".into(),
                },
                window,
            );
            assert_eq!(view.preview_status(), "Last rendered preview");
            cx.notify();
        });
    });
    assert!(cx.debug_bounds("preview-compiling").is_none());
}

#[gpui::test]
fn sidebar_adds_nested_sections_and_keeps_names_separate_from_source(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);

    let document = bounds(&mut cx, "current-document");
    cx.simulate_click(document.center(), Modifiers::default());
    let pane = bounds(&mut cx, "section-source");
    cx.update(|window, cx| {
        let source = workspace.read(cx).source_editor().read(cx);
        assert!(source.focus_handle(cx).is_focused(window));
        assert!(source.text_origin_offset().unwrap() > px(0.));
        assert!(source.input_bounds().size.height > px(100.));
        assert!(source.input_bounds().bottom() <= pane.bottom());
    });

    let add = bounds(&mut cx, "add-section-child");
    cx.simulate_click(add.center(), Modifiers::default());
    cx.run_until_parked();
    let first_section = cx.update(|window, cx| {
        let view = workspace.read(cx);
        let id = view.selected_section().expect("new section is selected");
        assert!(
            view.section_name_input()
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
        assert_eq!(view.history.document().blocks[0].kind, BlockKind::Heading);
        id
    });
    cx.simulate_input("Methods");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().blocks[0].text, "Methods");
        assert!(
            view.source_editor()
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
        assert_eq!(
            view.history.document().section_source(Some(first_section)),
            Some(String::new())
        );
    });
    cx.simulate_input(r"\begin{equation}x^2 + y^2 = z^2\end{equation}");
    cx.run_until_parked();

    let heading = bounds(&mut cx, "outline-heading-0");
    cx.simulate_click(heading.center(), Modifiers::default());
    let add = bounds(&mut cx, "add-section-child");
    cx.simulate_click(add.center(), Modifiers::default());
    cx.run_until_parked();
    let second_section = cx.update(|window, cx| {
        let view = workspace.read(cx);
        let id = view.selected_section().expect("new subsection is selected");
        assert!(
            view.section_name_input()
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
        id
    });
    cx.simulate_input("Procedure");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_input(r"\frac{a}{b}");
    cx.run_until_parked();

    let subsection = bounds(&mut cx, "outline-heading-2");
    cx.simulate_click(subsection.center(), Modifiers::default());
    let add = bounds(&mut cx, "add-section-child");
    cx.simulate_click(add.center(), Modifiers::default());
    cx.run_until_parked();
    let third_section = cx.update(|window, cx| {
        let view = workspace.read(cx);
        let id = view
            .selected_section()
            .expect("new subsubsection is selected");
        assert!(
            view.section_name_input()
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
        id
    });
    cx.simulate_input("Details");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_input(r"\text{deep body}");
    cx.run_until_parked();

    let deep_source = cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.selected_section(), Some(third_section));
        view.history
            .document()
            .section_source(Some(third_section))
            .unwrap()
    });
    click(&mut cx, "rename-section");
    cx.simulate_input("Fine detail");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    cx.update(|window, cx| {
        let view = workspace.read(cx);
        let document = view.history.document();
        assert_eq!(view.selected_section(), Some(third_section));
        assert_eq!(document.blocks[0].text, "Methods");
        assert_eq!(document.blocks[0].kind, BlockKind::Heading);
        assert_eq!(document.blocks[1].kind, BlockKind::RawLatex);
        assert_eq!(
            document.blocks[1].text,
            r"\begin{equation}x^2 + y^2 = z^2\end{equation}"
        );
        assert_eq!(document.blocks[2].text, "Procedure");
        assert_eq!(document.blocks[2].kind, BlockKind::Subheading);
        assert_eq!(document.blocks[3].kind, BlockKind::RawLatex);
        assert_eq!(document.blocks[3].text, r"\frac{a}{b}");
        assert_eq!(document.blocks[4].text, "Fine detail");
        assert_eq!(document.blocks[4].kind, BlockKind::Subsubheading);
        assert_eq!(
            document.section_source(Some(third_section)),
            Some(deep_source)
        );
        assert!(
            view.source_editor()
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
        assert_eq!(view.source_editor().read(cx).value(), r"\text{deep body}");
    });
    assert_ne!(first_section, second_section);
    assert_ne!(second_section, third_section);
}

fn open_section_menu(cx: &mut VisualTestContext, selector: &'static str) {
    let position = bounds(cx, selector).center();
    open_section_menu_at(cx, position);
}

fn open_section_menu_at(cx: &mut VisualTestContext, position: gpui::Point<Pixels>) {
    cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, _| {
        assert!(
            window
                .context_stack()
                .last()
                .is_some_and(|context| context.contains("PopupMenu"))
        );
    });
}

#[gpui::test]
fn sidebar_context_menu_adds_children_to_the_clicked_row(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    for (row, kind) in [
        ("current-document", BlockKind::Heading),
        ("outline-heading-0", BlockKind::Subheading),
        ("outline-heading-1", BlockKind::Subsubheading),
    ] {
        focus_body(&mut cx);
        open_section_menu(&mut cx, row);
        cx.update(|_, cx| assert_eq!(workspace.read(cx).selected_section(), None));
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let view = workspace.read(cx);
            let block = view.history.document().blocks.last().unwrap();
            assert_eq!(block.kind, kind);
            assert_eq!(view.selected_section(), Some(block.id));
            assert!(
                view.section_name_input()
                    .focus_handle(cx)
                    .is_focused(window)
            );
        });
    }

    focus_body(&mut cx);
    open_section_menu(&mut cx, "outline-heading-2");
    cx.simulate_keystrokes("down down enter");
    assert!(
        app.has_pending_prompt(),
        "deepest rows offer rename and removal, not a fourth level"
    );
    app.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
}

#[gpui::test]
fn sidebar_background_menu_adds_to_the_root_regardless_of_selection(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let mut document = Document::new();
    let section = Block::new(BlockKind::Heading);
    let original = section.id;
    document.blocks = vec![section];
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.replace_document(document, window, cx));
    });
    let row = bounds(&mut cx, "outline-heading-0");
    cx.simulate_click(row.center(), Modifiers::default());

    let footer = bounds(&mut cx, "add-section-child");
    assert!(row.bottom() < footer.top());
    open_section_menu_at(
        &mut cx,
        point(row.center().x, (row.bottom() + footer.top()) / 2.),
    );
    cx.update(|_, cx| assert_eq!(workspace.read(cx).selected_section(), Some(original)));
    cx.simulate_keystrokes("down enter");
    cx.update(|window, cx| {
        let view = workspace.read(cx);
        let [first, added] = view.history.document().blocks.as_slice() else {
            panic!("expected two top-level sections");
        };
        assert_eq!(first.id, original);
        assert_eq!(added.kind, BlockKind::Heading);
        assert_eq!(view.selected_section(), Some(added.id));
        assert!(
            view.section_name_input()
                .focus_handle(cx)
                .is_focused(window)
        );
    });
}

#[gpui::test]
fn sidebar_context_menu_removes_a_branch_after_confirmation_and_supports_undo(
    app: &mut TestAppContext,
) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let mut document = Document::new();
    document.blocks = [
        (BlockKind::Paragraph, "Front matter"),
        (BlockKind::Heading, "Methods"),
        (BlockKind::Paragraph, "Parent body"),
        (BlockKind::Subheading, "Procedure"),
        (BlockKind::RawLatex, "Procedure body"),
        (BlockKind::Subsubheading, "Details"),
        (BlockKind::RawLatex, "Nested body"),
        (BlockKind::Subheading, "Sibling"),
        (BlockKind::Paragraph, "Sibling body"),
        (BlockKind::Heading, "Results"),
    ]
    .map(|(kind, text)| Block {
        text: text.into(),
        ..Block::new(kind)
    })
    .into();
    let original = document.blocks.clone();
    let parent = original[1].id;
    let active = original[5].id;
    let remaining = [&original[..3], &original[7..]].concat();
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.replace_document(document, window, cx));
    });
    let details = bounds(&mut cx, "outline-heading-5");
    cx.simulate_click(details.center(), Modifiers::default());
    let disclosure = bounds(&mut cx, "section-disclosure-2");
    cx.simulate_click(disclosure.center(), Modifiers::default());
    assert!(cx.debug_bounds("outline-heading-5").is_none());

    for answer in ["Cancel", "Remove"] {
        open_section_menu(&mut cx, "outline-heading-3");
        cx.simulate_keystrokes("down down down enter");
        assert!(app.has_pending_prompt());
        cx.update(|_, cx| {
            let view = workspace.read(cx);
            assert_eq!(view.selected_section(), Some(active));
            assert_eq!(view.history.document().blocks, original);
        });
        app.simulate_prompt_answer(answer);
        cx.run_until_parked();
    }
    cx.update(|window, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().blocks, remaining);
        assert_eq!(view.selected_section(), Some(parent));
        assert_eq!(view.source_editor().read(cx).value(), "Parent body");
        assert!(view.source_editor().focus_handle(cx).is_focused(window));
    });

    cx.simulate_keystrokes(&primary_key("z"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().blocks, original);
        assert_eq!(view.selected_section(), Some(active));
        assert_eq!(view.source_editor().read(cx).value(), "Nested body");
    });
    cx.simulate_keystrokes(&primary_key("shift-z"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().blocks, remaining);
        assert_eq!(view.selected_section(), Some(parent));
    });

    open_section_menu(&mut cx, "outline-heading-5");
    cx.simulate_keystrokes("down down down enter");
    app.simulate_prompt_answer("Remove");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().blocks, remaining[..5]);
        assert_eq!(view.selected_section(), Some(parent));
    });

    open_section_menu(&mut cx, "outline-heading-1");
    cx.simulate_keystrokes("down down down enter");
    app.simulate_prompt_answer("Remove");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().blocks, original[..1]);
        assert_eq!(view.selected_section(), None);
        assert_eq!(view.source_editor().read(cx).value(), "Front matter");
    });
}

fn start_section_drag(cx: &mut VisualTestContext, source: &'static str) {
    let start = bounds(cx, source).center();
    let modifiers = Modifiers::default();
    cx.simulate_mouse_down(start, MouseButton::Left, modifiers);
    cx.simulate_mouse_move(start + point(px(8.), px(0.)), MouseButton::Left, modifiers);
    cx.update(|_, cx| assert_eq!(cx.has_active_drag(), source != "current-document"));
}

fn start_drag_to_editor(cx: &mut VisualTestContext, source: &'static str) {
    assert!(cx.debug_bounds("section-source").is_none());
    start_section_drag(cx, source);
    let editor = bounds(cx, "editor-tab").center();
    cx.simulate_mouse_move(editor, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("section-source").is_some());
    cx.update(|_, cx| assert!(cx.has_active_drag()));
}

fn drop_on_row(cx: &mut VisualTestContext, target: &'static str, y: f32) {
    let target = bounds(cx, target);
    let end = point(target.center().x, target.origin.y + target.size.height * y);
    let modifiers = Modifiers::default();
    cx.simulate_mouse_move(end, MouseButton::Left, modifiers);
    cx.simulate_mouse_up(end, MouseButton::Left, modifiers);
    cx.run_until_parked();
}

fn drag_section_row(
    cx: &mut VisualTestContext,
    source: &'static str,
    target: &'static str,
    y: f32,
) {
    start_section_drag(cx, source);
    drop_on_row(cx, target, y);
}

#[gpui::test]
fn sidebar_drag_reorders_and_reparents_whole_branches(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let mut document = Document::new();
    document.blocks = [
        (BlockKind::Paragraph, "Front matter"),
        (BlockKind::Heading, "Methods"),
        (BlockKind::Paragraph, "Parent body"),
        (BlockKind::Subheading, "Procedure"),
        (BlockKind::RawLatex, "Procedure body"),
        (BlockKind::Subsubheading, "Details"),
        (BlockKind::RawLatex, "Nested body"),
        (BlockKind::Heading, "Results"),
        (BlockKind::Paragraph, "Results body"),
        (BlockKind::Subheading, "Existing child"),
    ]
    .map(|(kind, text)| Block {
        text: text.into(),
        ..Block::new(kind)
    })
    .into();
    document.blocks[2].marks = vec![Mark {
        range: 0..6,
        style: TextStyle::Bold,
    }];
    let original = document.blocks.clone();
    let active = original[5].id;
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.replace_document(document, window, cx));
    });
    let details = bounds(&mut cx, "outline-heading-5");
    cx.simulate_click(details.center(), Modifiers::default());
    let editor = cx.update(|_, cx| workspace.read(cx).source_editor().clone());

    for (from, to, y) in [
        ("current-document", "outline-heading-7", 0.5),
        ("outline-heading-1", "outline-heading-3", 0.5),
        ("outline-heading-1", "outline-heading-7", 0.5),
        ("outline-heading-3", "outline-heading-3", 0.1),
        ("outline-heading-1", "outline-heading-7", 0.1),
    ] {
        drag_section_row(&mut cx, from, to, y);
        cx.update(|_, cx| {
            let view = workspace.read(cx);
            assert_eq!(view.history.document().blocks, original);
            assert_eq!(view.source_revision, 0);
            assert_eq!(view.selected_section(), Some(active));
        });
    }

    drag_section_row(&mut cx, "outline-heading-1", "outline-heading-7", 0.9);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(
            view.history.document().blocks,
            [&original[..1], &original[7..], &original[1..7]].concat()
        );
        assert_eq!(view.source_revision, 1);
        assert_eq!(view.source_editor(), &editor);
        assert_eq!(view.selected_section(), Some(active));
    });
    drag_section_row(&mut cx, "outline-heading-4", "outline-heading-1", 0.1);
    cx.update(|_, cx| assert_eq!(workspace.read(cx).history.document().blocks, original));

    let disclosure = bounds(&mut cx, "section-disclosure-4");
    cx.simulate_click(disclosure.center(), Modifiers::default());
    assert!(cx.debug_bounds("outline-heading-9").is_none());
    drag_section_row(&mut cx, "outline-heading-3", "outline-heading-7", 0.5);
    let reparented = [&original[..3], &original[7..], &original[3..7]].concat();
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().blocks, reparented);
        assert_eq!(view.source_editor(), &editor);
        assert_eq!(view.source_editor().read(cx).value(), "Nested body");
        assert_eq!(view.selected_section(), Some(active));
    });
    assert!(
        cx.debug_bounds("outline-heading-6").is_some(),
        "drop reveals the branch"
    );

    drag_section_row(&mut cx, "outline-heading-6", "current-document", 0.5);
    let mut promoted = reparented.clone();
    promoted[6].kind = BlockKind::Heading;
    promoted[8].kind = BlockKind::Subheading;
    cx.update(|_, cx| assert_eq!(workspace.read(cx).history.document().blocks, promoted));
    let undo = primary_key("z");
    for (key, expected) in [
        (undo.as_str(), &reparented),
        (undo.as_str(), &original),
        (redo_key(), &reparented),
        (redo_key(), &promoted),
    ] {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        cx.update(|_, cx| {
            let view = workspace.read(cx);
            assert_eq!(&view.history.document().blocks, expected);
            assert_eq!(view.selected_section(), Some(active));
        });
    }
}

#[gpui::test]
fn sidebar_drag_highlights_the_full_row_for_a_valid_center_drop(app: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme as _;

    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let mut document = Document::new();
    document.blocks = ["Methods", "Results"]
        .map(|text| Block {
            text: text.into(),
            ..Block::new(BlockKind::Heading)
        })
        .into();
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.replace_document(document, window, cx));
    });

    let source = bounds(&mut cx, "outline-heading-0");
    let target = bounds(&mut cx, "outline-heading-1");
    let modifiers = Modifiers::default();
    start_section_drag(&mut cx, "outline-heading-0");
    for (row, y, highlight) in [
        (source, 0.5, false),
        (target, 0.5, true),
        (target, 0.9, false),
    ] {
        let cursor = point(row.center().x, row.origin.y + row.size.height * y);
        cx.simulate_mouse_move(cursor, MouseButton::Left, modifiers);
        cx.update(|window, cx| {
            let tint = gpui::Background::from(cx.theme().tokens.drop_target);
            let painted: Vec<_> = window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.background == tint)
                .map(|quad| quad.bounds)
                .collect();
            if highlight {
                assert_eq!(painted, [row.scale(window.scale_factor())]);
            } else {
                assert!(painted.is_empty());
            }
        });
    }
    cx.simulate_mouse_up(source.center(), MouseButton::Left, modifiers);
}

#[gpui::test]
fn sidebar_drag_preview_keeps_its_top_left_at_the_cursor(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let mut document = Document::new();
    document.blocks = [
        "Methods",
        "A longer section title to exercise preview truncation",
    ]
    .map(|text| Block {
        text: text.into(),
        ..Block::new(BlockKind::Heading)
    })
    .into();
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.replace_document(document, window, cx));
    });

    let (viewport, device_pixel) =
        cx.update(|window, _| (window.viewport_size(), px(1. / window.scale_factor())));
    let near_edge = point(viewport.width - px(12.), viewport.height - px(12.));
    let modifiers = Modifiers::default();
    for row in ["outline-heading-0", "outline-heading-1"] {
        let mut size = None;
        for (x, y) in [(0.15, 0.2), (0.8, 0.8)] {
            let row = bounds(&mut cx, row);
            let start = row.origin + point(row.size.width * x, row.size.height * y);
            cx.simulate_mouse_down(start, MouseButton::Left, modifiers);
            cx.simulate_mouse_move(start + point(px(8.), px(0.)), MouseButton::Left, modifiers);
            for cursor in [point(px(300.), px(220.)), near_edge] {
                cx.simulate_mouse_move(cursor, MouseButton::Left, modifiers);
                let preview = bounds(&mut cx, "section-drag-preview");
                // GPUI snaps the preview's local offset, not the fractional drag origin.
                let delta = preview.origin - cursor;
                assert!(delta.x.abs() <= device_pixel && delta.y.abs() <= device_pixel);
                assert!(preview.size.width > px(0.) && preview.size.height > px(0.));
                assert_eq!(preview.size, *size.get_or_insert(preview.size));
            }
            cx.simulate_mouse_up(near_edge, MouseButton::Left, modifiers);
        }
    }
}

#[gpui::test]
fn sidebar_drag_cannot_edit_a_reopened_document(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let mut document = Document::new();
    document.blocks = ["Methods", "Results"]
        .map(|text| Block {
            text: text.into(),
            ..Block::new(BlockKind::Heading)
        })
        .into();
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.replace_document(document.clone(), window, cx)
        });
    });
    start_section_drag(&mut cx, "outline-heading-0");
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.replace_document(document.clone(), window, cx)
        });
    });
    drop_on_row(&mut cx, "outline-heading-1", 0.9);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().blocks, document.blocks);
        assert!(!view.history.can_undo());
    });
}

#[gpui::test]
fn section_editor_projects_only_root_and_immediate_heading_bodies(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    let mut document = Document::new();
    document.blocks = vec![
        Block {
            text: "Root front matter".into(),
            ..Block::new(BlockKind::Paragraph)
        },
        Block {
            text: "Methods".into(),
            ..Block::new(BlockKind::Heading)
        },
        Block {
            text: "Methods direct body".into(),
            marks: vec![Mark {
                range: 8..14,
                style: TextStyle::Bold,
            }],
            ..Block::new(BlockKind::Paragraph)
        },
        Block {
            text: r"\int_0^1 x\,dx".into(),
            ..Block::new(BlockKind::Equation)
        },
        Block {
            text: "Procedure".into(),
            ..Block::new(BlockKind::Subheading)
        },
        Block {
            text: r"x^2 + y^2".into(),
            ..Block::new(BlockKind::Equation)
        },
        Block {
            text: "Details".into(),
            ..Block::new(BlockKind::Subsubheading)
        },
        Block {
            text: r"\label{deep-only}".into(),
            ..Block::new(BlockKind::RawLatex)
        },
        Block {
            text: "Limitations".into(),
            ..Block::new(BlockKind::Subheading)
        },
        Block {
            text: r"\label{sibling-only}".into(),
            ..Block::new(BlockKind::RawLatex)
        },
        Block {
            text: "Results".into(),
            ..Block::new(BlockKind::Heading)
        },
        Block {
            text: "Results body".into(),
            ..Block::new(BlockKind::Paragraph)
        },
    ];
    let original = document.clone();
    let methods = document.blocks[1].id;
    let procedure = document.blocks[4].id;
    let details = document.blocks[6].id;
    let limitations = document.blocks[8].id;
    let results = document.blocks[10].id;
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.replace_document(document, window, cx))
    });

    let root = bounds(&mut cx, "current-document");
    cx.simulate_click(root.center(), Modifiers::default());
    let root_source = assert_selected_source_matches_projection(&workspace, &mut cx, None);
    assert_eq!(root_source, "Root front matter");
    assert!(!root_source.contains("Methods"));
    assert!(!root_source.contains(r"\section*"));

    let methods_entry = bounds(&mut cx, "outline-heading-1");
    cx.simulate_click(methods_entry.center(), Modifiers::default());
    let methods_source =
        assert_selected_source_matches_projection(&workspace, &mut cx, Some(methods));
    assert!(methods_source.contains(r"\textbf{direct}"));
    assert!(methods_source.contains(r"\["));
    assert!(methods_source.contains(r"\int_0^1 x\,dx"));
    assert!(!methods_source.contains("Procedure"));
    assert!(!methods_source.contains("deep-only"));
    assert!(!methods_source.contains("sibling-only"));
    assert!(!methods_source.contains(r"\section*"));

    let procedure_entry = bounds(&mut cx, "outline-heading-4");
    cx.simulate_click(procedure_entry.center(), Modifiers::default());
    let procedure_source =
        assert_selected_source_matches_projection(&workspace, &mut cx, Some(procedure));
    assert!(procedure_source.contains(r"x^2 + y^2"));
    assert!(!procedure_source.contains("Details"));
    assert!(!procedure_source.contains("deep-only"));
    assert!(!procedure_source.contains("sibling-only"));
    assert!(!procedure_source.contains(r"\subsection*"));

    let details_entry = bounds(&mut cx, "outline-heading-6");
    cx.simulate_click(details_entry.center(), Modifiers::default());
    let details_source =
        assert_selected_source_matches_projection(&workspace, &mut cx, Some(details));
    assert_eq!(details_source, r"\label{deep-only}");
    assert!(!details_source.contains("sibling-only"));

    let limitations_entry = bounds(&mut cx, "outline-heading-8");
    cx.simulate_click(limitations_entry.center(), Modifiers::default());
    let sibling_source =
        assert_selected_source_matches_projection(&workspace, &mut cx, Some(limitations));
    assert_eq!(sibling_source, r"\label{sibling-only}");
    assert!(!sibling_source.contains("Results"));

    let results_entry = bounds(&mut cx, "outline-heading-10");
    cx.simulate_click(results_entry.center(), Modifiers::default());
    let results_source =
        assert_selected_source_matches_projection(&workspace, &mut cx, Some(results));
    assert_eq!(results_source, "Results body");

    cx.update(|_, cx| assert_eq!(*workspace.read(cx).history.document(), original));
}

#[gpui::test]
fn section_switch_commits_queued_source_and_name_to_the_outgoing_section(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    let mut document = Document::new();
    let heading = Block {
        text: "Methods".into(),
        ..Block::new(BlockKind::Heading)
    };
    let section = heading.id;
    document.blocks.push(heading);
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.replace_document(document, window, cx);
            view.rename_section(None, window, cx);
        });
    });
    cx.update(|window, cx| {
        let source = workspace.read(cx).source_editor().clone();
        let title = workspace.read(cx).section_name_input().clone();
        source.update(cx, |editor, cx| editor.replace("Root preface", window, cx));
        title.update(cx, |input, cx| input.replace("Root title", window, cx));
        workspace.update(cx, |view, cx| {
            view.jump_to_section(Some(section), window, cx)
        });
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.selected_section(), Some(section));
        assert!(view.source_editor().read(cx).value().is_empty());
        assert_eq!(view.section_name_input().read(cx).value(), "Methods");
        assert_eq!(
            view.history.document().section_source(None).as_deref(),
            Some("Root preface")
        );
        assert_eq!(view.history.document().title, "Root title");
    });
}

#[gpui::test]
fn locate_answers_open_the_section_and_place_the_cursor(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    let (methods, results, offset) = cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            let mut document = Document::new();
            document.blocks = [
                (BlockKind::RawLatex, "front matter"),
                (BlockKind::Heading, "Methods"),
                (BlockKind::RawLatex, "alpha body\nbeta body word"),
                (BlockKind::Subheading, "Results"),
                (BlockKind::RawLatex, "deep word"),
            ]
            .map(|(kind, text)| Block {
                text: text.into(),
                ..Block::new(kind)
            })
            .into();
            let methods = document.blocks[1].id;
            let results = document.blocks[3].id;
            view.replace_document(document, window, cx);
            let generated = view.history.document().generate();
            let offset = generated.source.find("beta body").unwrap();
            (methods, results, offset)
        })
    });
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.jump_to_located(offset..offset, None, 0., window, cx)
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.selected_section(), Some(methods));
        let editor = view.source_editor().read(cx);
        assert_eq!(editor.value(), "alpha body\nbeta body word");
        assert_eq!(editor.selected_range(), 11..11);
        assert!(editor.focus_handle(cx).is_focused(window));
    });

    // A hit word places the cursor at its end, choosing among repeated words by
    // the click's progress through the paragraph.
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            let generated = view.history.document().generate();
            let start = generated.source.find("alpha body").unwrap();
            let end = generated.source.find("word").unwrap() + "word".len();
            view.jump_to_located(start..end, Some("body"), 0.64, window, cx);
            assert_eq!(view.selected_section(), Some(methods));
            // The second "body" (in "beta body word") ends at editor offset 20.
            assert_eq!(view.source_editor().read(cx).selected_range(), 20..20);
            view.jump_to_located(start..end, Some("body"), 0.1, window, cx);
            // Early progress chooses the first "body", ending at offset 10.
            assert_eq!(view.source_editor().read(cx).selected_range(), 10..10);
            // A word that does not occur falls back to the range start.
            view.jump_to_located(start..end, Some("missing"), 0.5, window, cx);
            assert_eq!(view.source_editor().read(cx).selected_range(), 0..0);
        });
    });

    // A matching pending answer jumps; a stale revision or unknown id does not.
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            let generated = view.history.document().generate();
            let deep = generated.source.find("deep word").unwrap();
            let revision = view.source_revision;
            view.pending_locate = Some(super::PendingLocate {
                id: 7,
                revision,
                word: None,
                progress: 0.,
                purpose: super::LocatePurpose::ReverseSearch,
            });
            view.receive_located(7, Located::Source(deep..deep + 4), window, cx);
            assert_eq!(view.selected_section(), Some(results));
            assert_eq!(view.source_editor().read(cx).selected_range(), 0..0);

            view.jump_to_section(None, window, cx);
            view.pending_locate = Some(super::PendingLocate {
                id: 8,
                revision: revision + 1,
                word: None,
                progress: 0.,
                purpose: super::LocatePurpose::ReverseSearch,
            });
            view.receive_located(8, Located::Source(deep..deep + 4), window, cx);
            assert_eq!(view.selected_section(), None);
            view.pending_locate = Some(super::PendingLocate {
                id: 9,
                revision,
                word: None,
                progress: 0.,
                purpose: super::LocatePurpose::ReverseSearch,
            });
            view.receive_located(10, Located::Source(deep..deep + 4), window, cx);
            assert_eq!(view.selected_section(), None);
            view.receive_located(9, Located::Unmapped, window, cx);
            assert_eq!(view.selected_section(), None);
        });
    });
}

#[gpui::test]
fn cached_preview_frames_yield_to_live_frames_and_stale_revisions(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    cx.update(|window, cx| {
        workspace.update(cx, |view, _| {
            let revision = view.source_revision;
            let cached = |revision| {
                // One natively decoded page, like the live pipeline produces.
                let page = crate::render::Page::decode(serde_json::json!({
                    "kind": "page", "unit": "sp",
                    "page_width": 21313290, "page_height": 23681433,
                    "fonts": {}, "flags": {}, "other": [],
                    "lines": [{
                        "unit": 7, "row": 1, "x": 493540, "y": 4935400,
                        "w": 4935400, "h": 493540, "d": 98708,
                        "items": [["r", 493540, 4441860, 4935400, 493540]]
                    }]
                }))
                .unwrap();
                Update::CachedFrame(Frame {
                    revision,
                    pages: Arc::from([PreparedPage {
                        size: (432., 480.),
                        drawing: Drawing::Native(Arc::new(page)),
                    }]),
                    timing: Timing::Layout {
                        wall_ms: 0,
                        converged: true,
                    },
                })
            };
            // A cached frame for any other revision never shows.
            view.receive(cached(revision + 1), window);
            assert!(view.frame.is_none());
            // A current cached frame shows while no live frame has arrived.
            view.receive(cached(revision), window);
            assert!(matches!(
                view.frame.as_ref().unwrap().pages[0].drawing,
                Drawing::Native(_)
            ));
            // A live frame replaces it...
            view.receive(
                Update::Frame(Frame {
                    revision,
                    pages: Arc::from([]),
                    timing: Timing::Layout {
                        wall_ms: 0,
                        converged: true,
                    },
                }),
                window,
            );
            assert!(view.frame.as_ref().unwrap().pages.is_empty());
            // ...and later cached frames are ignored.
            view.receive(cached(revision), window);
            assert!(view.frame.as_ref().unwrap().pages.is_empty());
        })
    });
}

#[gpui::test]
fn double_clicking_a_preview_row_sends_a_locate_query(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    let mut locate_rx = cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            // One native page whose single row belongs to capture unit 7 and
            // covers page-local x 10..110, y 90..102 logical pixels.
            let page = crate::render::Page::decode(serde_json::json!({
                "kind": "page", "unit": "sp",
                "page_width": 21313290, "page_height": 23681433,
                "fonts": {}, "flags": {}, "other": [],
                "lines": [{
                    "unit": 7, "row": 1, "x": 493540, "y": 4935400,
                    "w": 4935400, "h": 493540, "d": 98708,
                    "items": [["r", 493540, 4441860, 4935400, 493540]]
                }]
            }))
            .unwrap();
            let prepared = crate::preview::PreparedPage {
                size: page.logical_size(),
                drawing: crate::preview::Drawing::Native(Arc::new(page)),
            };
            let revision = view.source_revision;
            view.receive(
                Update::Frame(Frame {
                    revision,
                    pages: Arc::from([prepared]),
                    timing: Timing::Layout {
                        wall_ms: 0,
                        converged: true,
                    },
                }),
                window,
            );
            cx.notify();
            let (source, _) = tokio::sync::watch::channel(view.source());
            let (locate, locate_rx) = tokio::sync::mpsc::channel(4);
            let (_, done) = tokio::sync::oneshot::channel();
            view.flight.replace(Some(super::Compilation {
                awaiting_frame: false,
                source,
                locate,
                done,
                bundle: None,
            }));
            locate_rx
        })
    });
    cx.run_until_parked();
    let bounds = cx
        .debug_bounds("preview-page-0")
        .expect("rendered preview page");
    // The workspace starts at ZOOM[DEFAULT_ZOOM] = 0.65; click page-local (50, 95).
    let scale = 0.65;
    let position = point(
        bounds.origin.x + px(50. * scale),
        bounds.origin.y + px(95. * scale),
    );
    cx.simulate_event(MouseDownEvent {
        position,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    let query = locate_rx
        .try_recv()
        .expect("double-click sent a locate query");
    let LocateQuery::Reverse { unit, .. } = query else {
        panic!("expected a reverse locate query");
    };
    assert_eq!(unit, 7);
    cx.update(|_, cx| {
        assert!(workspace.read(cx).pending_locate.is_some());
    });
}

#[gpui::test]
fn folding_the_tree_does_not_close_the_selected_source(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    let heading = bounds(&mut cx, "outline-heading-4");
    cx.simulate_click(heading.center(), Modifiers::default());
    let (selected, editor) = cx.update(|_, cx| {
        let view = workspace.read(cx);
        (
            view.selected_section().unwrap(),
            view.source_editor().clone(),
        )
    });
    let disclosure = bounds(&mut cx, "section-disclosure-0");
    cx.simulate_click(disclosure.center(), Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("outline-heading-4").is_none());
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.selected_section(), Some(selected));
        assert_eq!(view.source_editor(), &editor);
    });
}

#[gpui::test]
fn source_names_and_section_creation_share_keyboard_undo_redo(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input("front");

    let add = bounds(&mut cx, "add-section-child");
    cx.simulate_click(add.center(), Modifiers::default());
    cx.run_until_parked();
    let section = cx.update(|_, cx| workspace.read(cx).selected_section().unwrap());
    cx.simulate_input("Methods");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_input(r"x^2 + y^2");
    cx.run_until_parked();

    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(document.section_source(None), Some("front".into()));
        assert_eq!(
            document.section_source(Some(section)),
            Some(r"x^2 + y^2".into())
        );
        assert_eq!(
            document
                .blocks
                .iter()
                .find(|block| block.id == section)
                .unwrap()
                .text,
            "Methods"
        );
    });

    cx.simulate_keystrokes(&primary_key("z"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(document.section_source(None), Some("front".into()));
        assert_eq!(document.section_source(Some(section)), Some(String::new()));
        assert_eq!(
            document
                .blocks
                .iter()
                .find(|block| block.id == section)
                .unwrap()
                .text,
            "Methods"
        );
    });
    cx.simulate_keystrokes(&primary_key("z"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert!(
            document
                .blocks
                .iter()
                .find(|block| block.id == section)
                .unwrap()
                .text
                .is_empty()
        );
    });
    cx.simulate_keystrokes(&primary_key("z"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert!(!document.blocks.iter().any(|block| block.id == section));
        assert_eq!(document.section_source(None), Some("front".into()));
    });

    cx.simulate_keystrokes(redo_key());
    cx.simulate_keystrokes(redo_key());
    cx.simulate_keystrokes(redo_key());
    cx.run_until_parked();
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(document.section_source(None), Some("front".into()));
        assert_eq!(
            document.section_source(Some(section)),
            Some(r"x^2 + y^2".into())
        );
        assert_eq!(
            document
                .blocks
                .iter()
                .find(|block| block.id == section)
                .unwrap()
                .text,
            "Methods"
        );
    });
}

#[gpui::test]
fn native_editor_handles_unicode_selection_and_clipboard_within_one_section(
    cx: &mut TestAppContext,
) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input("aé🦀b");
    let editor = cx.update(|_, cx| workspace.read(cx).source_editor().clone());
    cx.update(|_, cx| editor.update(cx, |input, cx| input.set_selected_range(1..7, cx)));

    cx.simulate_keystrokes(&primary_key("c"));
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("é🦀")
    );
    cx.simulate_keystrokes(&primary_key("x"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(
            workspace.read(cx).history.document().section_source(None),
            Some("ab".into())
        );
        assert_eq!(editor.read(cx).selected_range(), 1..1);
    });
    cx.simulate_keystrokes(&primary_key("v"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(
            workspace.read(cx).history.document().section_source(None),
            Some("aé🦀b".into())
        );
        assert_eq!(editor.read(cx).cursor(), "aé🦀".len());
    });
    cx.simulate_keystrokes("right backspace");
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(
            workspace.read(cx).history.document().section_source(None),
            Some("aé🦀".into())
        );
        assert_eq!(editor.read(cx).cursor(), "aé🦀".len());
    });
}

#[gpui::test]
fn sidebar_omits_block_dropdown_recents_and_recovery_drafts(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    wait_for(&workspace, &mut cx, |view| view.projects.lists_loaded);
    cx.update(|_, cx| {
        workspace.update(cx, |view, cx| {
            view.projects.recents = vec![storage::Recent {
                path: data.path().join("Recent.lus"),
                title: "Recent project".into(),
            }];
            view.projects.recoveries = vec![storage::Recovery {
                id: uuid::Uuid::new_v4(),
                path: None,
                title: "Recovery draft".into(),
            }];
            cx.notify();
        })
    });
    cx.run_until_parked();

    assert!(bounds(&mut cx, "current-document").size.width > px(0.));
    assert!(bounds(&mut cx, "add-section-child").size.width > px(0.));
    assert!(bounds(&mut cx, "project-actions").size.width > px(0.));
    for id in ["projects-home", "save-document", "export-project"] {
        assert!(cx.debug_bounds(id).is_none());
    }
    assert!(cx.debug_bounds("block-type").is_none());
    assert!(cx.debug_bounds("recent-0").is_none());
    assert!(cx.debug_bounds("recover-0").is_none());
    assert!(cx.debug_bounds("discard-0").is_none());
    browse_projects(&mut cx);
    for id in ["resume-project", "recent-0", "recover-0", "discard-0"] {
        assert!(bounds(&mut cx, id).size.width > px(0.));
    }
}

#[gpui::test]
fn sidebar_add_button_stays_at_the_bottom_while_the_outline_scrolls(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let pane = bounds(&mut cx, "sidebar-pane");
    let button = bounds(&mut cx, "add-section-child");
    assert_eq!(pane.bottom() - button.bottom(), px(12.));
    assert!(bounds(&mut cx, "current-document").bottom() < button.top());

    let mut document = Document::new();
    document.blocks = (0..100)
        .map(|index| Block {
            text: format!("Section {index}"),
            ..Block::new(BlockKind::Heading)
        })
        .collect();
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.replace_document(document, window, cx));
    });
    assert_eq!(bounds(&mut cx, "add-section-child"), button);
    assert!(cx.debug_bounds("outline-heading-99").is_none());

    cx.simulate_event(gpui::ScrollEvent {
        position: pane.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-6000.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    assert!(bounds(&mut cx, "outline-heading-99").bottom() <= button.top());
    assert_eq!(bounds(&mut cx, "add-section-child"), button);
}

#[gpui::test]
fn sidebar_material_tint_is_separate_from_the_opaque_writing_area(app: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme as _;

    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    cx.update(|_, cx| {
        // Exercise the palette and masking independently of the test window's
        // platform compositor, which doesn't implement AppKit blur.
        cx.set_global(crate::SidebarMaterial(true));
        workspace.update(cx, |_, cx| cx.notify());
    });
    let sidebar = bounds(&mut cx, "sidebar-pane");
    let source = bounds(&mut cx, "editor-pane");
    let preview = bounds(&mut cx, "preview-pane");
    let backing = bounds(&mut cx, "writing-corner-backing");
    let surface = bounds(&mut cx, "writing-surface");
    let footer = bounds(&mut cx, "preview-footer");
    assert_eq!(backing.origin, surface.origin);
    assert_eq!(backing.bottom(), surface.bottom());
    assert_eq!(backing.size.width, super::WORKSPACE_RADIUS);
    assert_eq!(source.bottom(), preview.bottom());
    assert_eq!(footer.left(), preview.left());
    assert_eq!(footer.right(), preview.right());
    assert_eq!(footer.bottom(), preview.bottom());
    assert_eq!(sidebar.top(), px(0.));
    assert_eq!(source.top(), sidebar.top());
    assert_eq!(preview.top(), source.top());
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        let scale = window.scale_factor();
        let tint = super::sidebar::sidebar_background(cx);
        assert!(tint.a >= 0.90 && tint.a < 1.0);
        let quads = window.painted_quads();
        assert!(
            quads
                .iter()
                .any(|quad| quad.bounds == sidebar.scale(scale) && quad.background == tint.into())
        );
        assert!(
            quads
                .iter()
                .any(|quad| quad.bounds == backing.scale(scale) && quad.background == tint.into())
        );
        let radius = super::WORKSPACE_RADIUS.scale(scale);
        // GPUI paints a rounded fill as a rectangular interior plus masked edge strips.
        for y in [surface.top() + px(1.), surface.bottom() - px(1.)] {
            let corner = point(surface.left() + px(1.), y).scale(scale);
            let card = quads
                .iter()
                .find(|quad| {
                    quad.bounds == surface.scale(scale)
                        && quad.background == cx.theme().background.into()
                        && quad.content_mask.bounds.contains(&corner)
                })
                .expect("rounded writing surface at its left edge");
            assert_eq!(card.corner_radii.top_left, radius);
            assert_eq!(card.corner_radii.bottom_left, radius);
            assert!(
                quads.iter().any(|quad| {
                    quad.bounds == surface.scale(scale)
                        && quad.border_color == cx.theme().border
                        && quad.corner_radii == card.corner_radii
                        && quad.border_widths.left == px(1.).scale(scale)
                        && quad.content_mask.bounds.contains(&corner)
                }),
                "the border follows the workspace radius"
            );
        }
        assert!(
            !quads.iter().any(|quad| {
                let edge = surface.left().scale(scale);
                quad.background == cx.theme().border.into()
                    && quad.bounds.size.width <= px(2.).scale(scale)
                    && quad.bounds.size.height == surface.size.height.scale(scale)
                    && (quad.bounds.left() - edge).0.abs() <= px(2.).scale(scale).0
            }),
            "no full-height splitter line over the curved edge"
        );
    });
}

#[gpui::test]
fn focused_title_keeps_a_border_without_an_outer_focus_ring(app: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme as _;

    let data = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_workspace(app, px(860.), data.path());
    cx.update(|_, cx| crate::apply_workspace_palette(cx));
    click(&mut cx, "rename-section");
    let input = bounds(&mut cx, "section-name");
    assert!(input.size.height >= px(32.));
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        let scale = window.scale_factor();
        let ring = cx.theme().ring;
        let quads = window.painted_quads();
        assert!(quads.iter().any(|quad| {
            quad.bounds == input.scale(scale)
                && quad.border_color == ring
                && quad.border_widths.left == px(1.).scale(scale)
        }));
        assert!(!quads.iter().any(|quad| {
            quad.border_color == ring.alpha(0.5)
                && quad.bounds.contains(&input.center().scale(scale))
                && quad.border_widths.left >= px(3.).scale(scale)
        }));
    });
}

#[gpui::test]
fn sidebar_rail_and_tree_use_the_same_selected_color(app: &mut TestAppContext) {
    use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};

    let data = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_workspace(app, px(1200.), data.path());
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        cx.update(|_, cx| {
            cx.set_reduce_motion(true);
            Theme::change(mode, None, cx);
            crate::apply_workspace_palette(cx);
        });
        let rail = bounds(&mut cx, "editor-tab");
        let root = bounds(&mut cx, "current-document");
        let heading = bounds(&mut cx, "outline-heading-4");
        for (selected, unselected) in [(root, heading), (heading, root)] {
            cx.simulate_click(selected.center(), Modifiers::default());
            cx.update(|window, cx| {
                let selected_color = cx.theme().list_active;
                let neutral = if mode == ThemeMode::Light {
                    0x0000001c
                } else {
                    0xffffff28
                };
                assert_eq!(selected_color, gpui::Hsla::from(gpui::rgba(neutral)));
                assert!(selected_color.a > 0. && selected_color.a < 1.);
                assert_ne!(selected_color, cx.theme().sidebar);
                let _ = window.draw(cx);
                let scale = window.scale_factor();
                let painted: Vec<_> = window
                    .painted_quads()
                    .into_iter()
                    .filter(|quad| quad.background == selected_color.into())
                    .map(|quad| quad.bounds)
                    .collect();
                for bounds in [rail, selected] {
                    assert!(
                        painted.contains(&bounds.scale(scale)),
                        "{bounds:?} vs {painted:?}"
                    );
                }
                assert!(!painted.contains(&unselected.scale(scale)));
            });
        }
    }
}

#[gpui::test]
fn source_editor_highlights_latex_with_the_active_theme(app: &mut TestAppContext) {
    use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};

    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            let mut document = Document::new();
            document.blocks = vec![Block {
                text: "\\frac{\n1\n}{2}\n".into(),
                ..Block::new(BlockKind::RawLatex)
            }];
            view.replace_document(document, window, cx);
        });
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        let _ = window.draw(cx);
        let view = workspace.read(cx);
        let editor = view.source_editor().read(cx);
        assert_eq!(editor.language_name().as_ref(), "latex");
        // The syntect backend parses the buffer on first render and reports
        // brace folds; no highlighter means no fold candidates.
        assert!(editor.display_map().is_fold_candidate(0));
    });

    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        cx.update(|_, cx| {
            Theme::change(mode, None, cx);
            crate::apply_workspace_palette(cx);
            let theme = cx.theme();
            // Highlight names the LaTeX syntax produces for commands, groups,
            // comments, math and section titles.
            for name in [
                "comment",
                "constant",
                "emphasis",
                "emphasis.strong",
                "function",
                "keyword",
                "number",
                "string",
                "title",
                "type",
            ] {
                let style = theme
                    .highlight_theme
                    .style(name)
                    .unwrap_or_else(|| panic!("{mode:?} has no {name} style"));
                let visible = style.color.is_some_and(|color| color.a > 0.)
                    || style.font_weight.is_some()
                    || style.font_style.is_some();
                assert!(visible, "{mode:?} {name} style is invisible");
            }
            for name in ["keyword", "comment", "string"] {
                let color = theme
                    .highlight_theme
                    .style(name)
                    .and_then(|style| style.color);
                assert_ne!(
                    color,
                    Some(theme.foreground),
                    "{mode:?} {name} matches plain text"
                );
            }
        });
    }
}

#[gpui::test]
fn sidebar_pages_keep_the_outline_and_restore_the_editor_split(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let project = bounds(&mut cx, "project-actions");
    let search = bounds(&mut cx, "search-outline");
    let rail = bounds(&mut cx, "sidebar-rail");
    let pane = bounds(&mut cx, "sidebar-pane");
    let outline = bounds(&mut cx, "sidebar-outline");
    assert!(project.right() < search.left());
    assert!(search.bottom() < rail.top());
    assert!(rail.bottom() < outline.top());
    let pages = [
        ("references-tab", "reference-manager"),
        ("assets-tab", "assets-panel"),
        ("settings-tab", "document-settings"),
        ("packages-tab", "packages-panel"),
    ];
    let mut previous = bounds(&mut cx, "editor-tab");
    for (selector, _) in pages {
        let row = bounds(&mut cx, selector);
        assert_eq!(row.left(), previous.left());
        assert_eq!(row.size.width, previous.size.width);
        assert!(row.top() >= previous.bottom());
        previous = row;
    }
    click(&mut cx, "outline-heading-4");
    let heading = bounds(&mut cx, "outline-heading-4");
    let (section, editor) = cx.update(|_, cx| {
        let view = workspace.read(cx);
        (
            view.selected_section().unwrap(),
            view.source_editor().clone(),
        )
    });
    let initial_width = bounds(&mut cx, "editor-pane").size.width;
    drag_divider(&mut cx, "preview-pane", -2., 64.);
    let editor_width = bounds(&mut cx, "editor-pane").size.width;
    assert!(editor_width > initial_width);

    for (tab, panel) in pages {
        click(&mut cx, tab);
        let page = bounds(&mut cx, "management-page");
        assert_eq!(page.left(), pane.right());
        assert_eq!(page.right(), px(1200.));
        assert!(page.contains(&bounds(&mut cx, panel).center()));
        for (_, other) in pages.into_iter().filter(|&(_, other)| other != panel) {
            assert!(cx.debug_bounds(other).is_none(), "unexpected page {other}");
        }
        assert!(cx.debug_bounds("editor-pane").is_none());
        assert!(cx.debug_bounds("preview-pane").is_none());
        assert_eq!(bounds(&mut cx, "outline-heading-4"), heading);
        click(&mut cx, tab);
        assert_eq!(bounds(&mut cx, "sidebar-pane"), pane);
        assert_eq!(bounds(&mut cx, "management-page"), page);
    }

    click(&mut cx, "editor-tab");
    assert!(cx.debug_bounds("management-page").is_none());
    assert_eq!(bounds(&mut cx, "editor-pane").size.width, editor_width);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.selected_section(), Some(section));
        assert_eq!(view.source_editor(), &editor);
        assert_eq!(view.source_revision, 0);
    });

    click(&mut cx, "settings-tab");
    assert!(bounds(&mut cx, "page-preset").bottom() < bounds(&mut cx, "font-size").top());
    click(&mut cx, "sidebar-toggle");
    let compact = bounds(&mut cx, "compact-sidebar");
    assert_eq!(bounds(&mut cx, "management-page").left(), compact.right());
    assert!(cx.debug_bounds("sidebar-outline").is_none());
    for selector in ["sidebar-rail", "project-actions", "search-outline"] {
        assert!(compact.contains(&bounds(&mut cx, selector).center()));
    }
    for id in ["projects-home", "save-document", "export-project"] {
        assert!(cx.debug_bounds(id).is_none());
    }
    click(&mut cx, "assets-tab");
    assert!(cx.debug_bounds("assets-panel").is_some());
    assert_eq!(bounds(&mut cx, "compact-sidebar"), compact);
    click(&mut cx, "sidebar-toggle");
    assert_eq!(bounds(&mut cx, "sidebar-pane"), pane);
    click(&mut cx, "current-document");
    assert!(cx.debug_bounds("management-page").is_none());
    assert_eq!(bounds(&mut cx, "editor-pane").size.width, editor_width);
    cx.update(|_, cx| assert_eq!(workspace.read(cx).selected_section(), None));
}

#[gpui::test]
fn outline_search_matches_source_and_opens_the_keyboard_selection(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let nested = cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            let mut document = Document::new();
            document.title = "Field notes".into();
            document.blocks = [
                (BlockKind::RawLatex, "Body only"),
                (BlockKind::Heading, "Study Methods"),
                (BlockKind::Subheading, "Study Results"),
                (BlockKind::RawLatex, "Nested body"),
            ]
            .map(|(kind, text)| Block {
                text: text.into(),
                ..Block::new(kind)
            })
            .into();
            let nested = document.blocks[2].id;
            view.replace_document(document, window, cx);
            window.activate_window();
            nested
        })
    });
    click(&mut cx, "assets-tab");
    click(&mut cx, "search-outline");
    assert!(cx.debug_bounds("outline-search").is_some());
    assert!(cx.debug_bounds("outline-search-root").is_some());

    cx.simulate_input("Not found");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(cx.debug_bounds("outline-search-empty").is_some());
    cx.simulate_keystrokes("enter");
    assert!(cx.debug_bounds("outline-search").is_some());

    cx.simulate_keystrokes(&primary_key("a"));
    cx.simulate_input("BODY");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(cx.debug_bounds("outline-search-root").is_some());
    assert!(cx.debug_bounds("outline-search-empty").is_none());
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("outline-search").is_none());
    assert!(cx.debug_bounds("section-source").is_some());
    cx.update(|window, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.selected_section(), Some(nested));
        let source = view.source_editor().read(cx);
        assert_eq!(source.value(), "Nested body");
        assert!(source.focus_handle(cx).is_focused(window));
    });
}

#[gpui::test]
fn sidebar_tooltips_follow_the_navigation_layout(cx: &mut TestAppContext) {
    use gpui_kit::component::Theme;

    let data = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_workspace(cx, px(860.), data.path());
    let marker = gpui::Hsla::from(gpui::rgb(0x7a135e));
    cx.update(|_, cx| {
        cx.set_reduce_motion(true);
        Theme::global_mut(cx).tokens.popover = marker.into();
    });
    cx.run_until_parked();

    for collapsed in [false, true] {
        if collapsed {
            let toggle = bounds(&mut cx, "sidebar-toggle");
            cx.simulate_click(toggle.center(), Modifiers::default());
        }
        for (selector, offset) in [("editor-tab", -4.), ("settings-tab", 4.)] {
            let button = bounds(&mut cx, selector);
            let cursor = point(button.center().x, button.center().y + px(offset));
            cx.simulate_mouse_move(cursor, None, Modifiers::default());
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
                let tip = window
                    .painted_quads()
                    .into_iter()
                    .find(|quad| quad.background == gpui::Background::from(marker));
                if collapsed {
                    let tip = tip
                        .expect("compact navigation icon paints a tooltip")
                        .bounds;
                    let button = button.scale(window.scale_factor());
                    assert!(
                        tip.left() > button.right(),
                        "{selector}: {tip:?} vs {button:?}"
                    );
                    assert!((tip.center().y - button.center().y).0.abs() <= window.scale_factor());
                } else {
                    assert!(
                        tip.is_none(),
                        "labeled row {selector} does not need a tooltip"
                    );
                }
            });
        }
    }
}

#[gpui::test]
fn document_settings_controls_change_generated_source_and_support_undo(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let blocks = cx.update(|_, cx| workspace.read(cx).history.document().blocks.clone());
    let settings = bounds(&mut cx, "settings-tab");
    cx.simulate_click(settings.center(), Modifiers::default());
    let click = |cx: &mut VisualTestContext, id| {
        let center = bounds(cx, id).center();
        cx.simulate_click(center, Modifiers::default());
    };
    for (selector, keys) in [
        ("page-preset", "down down enter"),
        ("paper-size", "down down enter"),
        ("page-orientation", "down down enter"),
    ] {
        click(&mut cx, selector);
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    }
    let type_number = |cx: &mut VisualTestContext, id, text| {
        click(cx, id);
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        });
        cx.simulate_input(text);
    };
    type_number(&mut cx, "margin-left", "4.25");
    cx.simulate_keystrokes("enter");
    type_number(&mut cx, "font-size", "13.5");
    click(&mut cx, "margin-right"); // Blur commits the pending body size.
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        let document = view.history.document();
        let layout = document.settings.page_layout();
        assert_eq!(document.settings.template, Template::Letter);
        assert_eq!(layout.paper, PaperSize::A4);
        assert_eq!(layout.orientation, Orientation::Landscape);
        assert_eq!(layout.margins.left, Length::from_cm("4.25").unwrap());
        assert_eq!(layout.margins.right, Length::from_cm("3").unwrap());
        assert_eq!(document.settings.font_size, FontSize::from_points("13.5").unwrap());
        assert_eq!(document.blocks, blocks);
        assert_eq!(view.source_revision, 5);
        let source = view.source().text;
        assert!(source.contains(r"\usepackage[a4paper,landscape,top=2cm,bottom=2cm,left=4.25cm,right=3cm,marginparwidth=1.75cm]{geometry}"));
        assert!(source.contains(r"\@setfontsize\normalsize{13.5pt}{16.2pt}"));
    });

    type_number(&mut cx, "margin-right", "50");
    cx.simulate_keystrokes("enter");
    assert!(cx.debug_bounds("document-settings-error").is_some());
    cx.update(|_, cx| assert_eq!(workspace.read(cx).source_revision, 5));
    click(&mut cx, "link-margins");
    type_number(&mut cx, "margin-top", "2.5");
    cx.simulate_keystrokes("enter");
    assert!(cx.debug_bounds("document-settings-error").is_none());
    cx.update(|_, cx| {
        let settings = workspace.read(cx).history.document().settings;
        assert_eq!(
            settings.page_layout().margins,
            PageMargins::all(Length::from_cm("2.5").unwrap())
        );
    });
    click(&mut cx, "advanced-layout");
    type_number(&mut cx, "margin-note-width", "1.5");
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| {
        let settings = workspace.read(cx).history.document().settings;
        assert_eq!(
            settings.page_layout().margin_note_width,
            Length::from_cm("1.5")
        );
    });
    click(&mut cx, "reset-page-preset");
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert!(view.history.document().settings.layout.is_none());
            assert_eq!(
                view.history.document().settings.font_size,
                FontSize::from_points("13.5").unwrap()
            );
            view.history_step(false, window, cx);
            assert_eq!(
                view.history
                    .document()
                    .settings
                    .page_layout()
                    .margin_note_width,
                Length::from_cm("1.5")
            );
            view.history_step(true, window, cx);
            assert!(view.history.document().settings.layout.is_none());
        });
    });
}

#[gpui::test]
fn sidebar_toggle_preserves_section_source(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input("Coverage text");

    let toggle = bounds(&mut cx, "sidebar-toggle");
    assert!(toggle.center().x < px(600.));
    cx.simulate_click(toggle.center(), Modifiers::default());
    cx.update(|_, cx| assert!(!workspace.read(cx).sidebar_open));
    let toggle = bounds(&mut cx, "sidebar-toggle");
    cx.simulate_click(toggle.center(), Modifiers::default());
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(view.sidebar_open);
        assert_eq!(
            view.history.document().section_source(None),
            Some("Coverage text".into())
        );
        assert_eq!(view.source_editor().read(cx).value(), "Coverage text");
    });
}

fn assert_selected_source_matches_projection(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    section: Option<uuid::Uuid>,
) -> String {
    cx.update(|window, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.selected_section(), section);
        let expected = view
            .history
            .document()
            .section_source(section)
            .expect("selected section has a projected source body");
        let editor = view.source_editor().read(cx);
        assert_eq!(editor.value(), expected);
        assert!(editor.focus_handle(cx).is_focused(window));
        expected
    })
}

#[gpui::test]
fn dragging_the_divider_resizes_both_panes(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_workspace(cx, px(1200.), data.path());
    let sidebar = bounds(&mut cx, "sidebar-pane");
    let editor = bounds(&mut cx, "editor-pane");
    let preview = bounds(&mut cx, "preview-pane");
    drag_divider(&mut cx, "preview-pane", -2., 96.);
    assert!(bounds(&mut cx, "editor-pane").size.width > editor.size.width);
    assert!(bounds(&mut cx, "preview-pane").size.width < preview.size.width);
    assert_eq!(bounds(&mut cx, "sidebar-pane"), sidebar);
}

#[gpui::test]
fn dragging_the_sidebar_divider_resizes_the_tree_and_keeps_its_width_when_toggled(
    cx: &mut TestAppContext,
) {
    let data = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_workspace(cx, px(1200.), data.path());
    let initial = bounds(&mut cx, "sidebar-pane");
    let row = bounds(&mut cx, "current-document");
    let inset = row.left() - initial.left();
    assert!(inset >= px(0.));
    assert_eq!(initial.right() - row.right(), inset);

    drag_divider(&mut cx, "editor-pane", 2., 96.);
    let wider = bounds(&mut cx, "sidebar-pane");
    assert_eq!(wider.size.width, initial.size.width + px(96.));
    assert_eq!(bounds(&mut cx, "editor-pane").left(), wider.right());
    let wider_row = bounds(&mut cx, "current-document");
    assert_eq!(wider_row.origin, row.origin);
    assert_eq!(wider_row.size.width, row.size.width + px(96.));
    assert_eq!(wider.right() - wider_row.right(), inset);

    for _ in 0..2 {
        let toggle = bounds(&mut cx, "sidebar-toggle");
        cx.simulate_click(toggle.center(), Modifiers::default());
    }
    assert_eq!(bounds(&mut cx, "sidebar-pane"), wider);

    drag_divider(&mut cx, "editor-pane", -2., -320.);
    assert_eq!(
        bounds(&mut cx, "sidebar-pane").size.width,
        super::MIN_SIDEBAR_WIDTH
    );
    assert_eq!(bounds(&mut cx, "preview-pane").right(), px(1200.));
}

#[gpui::test]
fn narrow_window_keeps_both_panes_visible(cx: &mut TestAppContext) {
    let width = px(860.);
    let data = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_workspace(cx, px(1200.), data.path());
    drag_divider(&mut cx, "editor-pane", 2., 96.);
    let wide_sidebar = bounds(&mut cx, "sidebar-pane").size.width;
    cx.simulate_resize(size(width, px(540.)));
    cx.run_until_parked();
    assert!(bounds(&mut cx, "sidebar-pane").size.width < wide_sidebar);
    assert_eq!(bounds(&mut cx, "preview-pane").right(), width);

    drag_divider(&mut cx, "editor-pane", -2., -64.);
    drag_divider(&mut cx, "preview-pane", 2., -320.);
    assert_eq!(
        bounds(&mut cx, "editor-pane").size.width,
        super::MIN_EDITOR_WIDTH
    );
    drag_divider(&mut cx, "preview-pane", -2., 400.);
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

    drag_divider(&mut cx, "editor-pane", 2., 320.);
    assert_eq!(
        bounds(&mut cx, "sidebar-pane").size.width,
        width - super::MIN_EDITOR_WIDTH - super::MIN_PREVIEW_WIDTH
    );
    assert_eq!(bounds(&mut cx, "preview-pane").right(), width);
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
    assert!(
        !app.has_pending_prompt(),
        "Canceling Open must not request preview"
    );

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
    stop_automatic_preview(app, &workspace, &mut cx);
    let document = bounds(&mut cx, "current-document");
    cx.simulate_click(document.center(), Modifiers::default());
    cx.simulate_input("Saved snapshot");
    let editor = cx.update(|_, cx| workspace.read(cx).source_editor().clone());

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
        assert_eq!(view.source_editor(), &editor);
        assert!(editor.read(cx).focus_handle(cx).is_focused(window));
        assert_eq!(
            view.history.document().section_source(None).as_deref(),
            Some("Saved snapshot plus later edits")
        );
    });
    assert_eq!(storage::load_project(&path).unwrap(), original);
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.replace_all("", window, cx)));
    drop(lock);

    wait_for_file_idle(&workspace, &mut cx);
    assert_eq!(
        storage::load_project(&path)
            .unwrap()
            .section_source(None)
            .as_deref(),
        Some("Saved snapshot")
    );
    cx.update(|window, cx| {
        let view = workspace.read(cx);
        assert_eq!(
            view.history.document().section_source(None),
            Some(String::new())
        );
        assert_eq!(view.history.document().blocks[0].kind, BlockKind::RawLatex);
        assert_eq!(
            view.projects.status(view.history.document()),
            "Unsaved changes"
        );
        assert_eq!(view.source_editor(), &editor);
        assert!(editor.read(cx).focus_handle(cx).is_focused(window));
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
    assert_eq!(recovered.section_source(None), Some(String::new()));
    assert_eq!(location, Some(path.canonicalize().unwrap()));
}

#[gpui::test]
fn structured_changes_undo_redo_and_reopen_from_a_named_project(app: &mut TestAppContext) {
    app.background_executor.allow_parking();
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    let before = cx.update(|_, cx| workspace.read(cx).history.document().clone());
    cx.update(|window, cx| {
        let editor = workspace.read(cx).source_editor().clone();
        editor.update(cx, |editor, cx| editor.replace(r"x^2 + 1", window, cx));
    });
    let after_source = cx.update(|_, cx| workspace.read(cx).history.document().clone());
    assert_eq!(after_source.section_source(None), Some(r"x^2 + 1".into()));
    cx.update(|_, cx| {
        workspace.update(cx, |view, cx| {
            assert!(view.edit(|document| document.title = "Round Trip".into(), cx));
        })
    });
    let after = cx.update(|_, cx| workspace.read(cx).history.document().clone());
    assert_eq!(after.blocks[0].kind, BlockKind::RawLatex);
    assert_eq!(after.section_source(None), Some(r"x^2 + 1".into()));
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.history_step(false, window, cx);
            assert_eq!(*view.history.document(), after_source);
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
    stop_automatic_preview(app, &reopened, &mut cx);
    cx.update(|_, cx| {
        let view = reopened.read(cx);
        assert_eq!(*view.history.document(), after);
        assert_eq!(view.projects.path.as_deref(), Some(path.as_path()));
        assert!(!view.projects.is_dirty(view.history.document()));
    });
}

#[gpui::test]
fn imported_latex_is_untrusted_and_first_save_prompts_for_a_lus_copy(app: &mut TestAppContext) {
    let input = tempfile::tempdir().unwrap();
    let source = r"\documentclass{article}\begin{document}\input{part}\end{document}";
    let entry = input.path().join("paper.tex");
    std::fs::write(&entry, source).unwrap();
    std::fs::write(input.path().join("part.tex"), "Companion text.").unwrap();
    std::fs::write(
        input.path().join("sources.bib"),
        "@book{test,title={Imported}}\n",
    )
    .unwrap();
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    cx.update(|window, cx| {
        cx.set_global(crate::WorkspaceWindow(
            window.window_handle(),
            workspace.downgrade(),
        ));
        crate::configure_menus(cx);
        window.activate_window();
    });
    app.update(|cx| cx.dispatch_action(&crate::ImportLatexProject));
    assert!(app.did_prompt_for_paths());
    app.simulate_path_prompt_response(|options| {
        assert!(options.files && options.directories && !options.multiple);
        Some(vec![input.path().to_path_buf()])
    });
    wait_for_file_idle(&workspace, &mut cx);
    decline_preview(app, &workspace, &mut cx);
    let assets_tab = bounds(&mut cx, "assets-tab");
    cx.simulate_click(assets_tab.center(), Modifiers::default());
    assert!(cx.debug_bounds("assets-panel").is_some());
    let table = data.path().join("table.csv");
    std::fs::write(&table, b"x,y\n1,2\n").unwrap();
    let add = bounds(&mut cx, "add-asset");
    cx.simulate_click(add.center(), Modifiers::default());
    assert!(app.did_prompt_for_paths());
    app.simulate_path_prompt_response(|_| Some(vec![table.clone()]));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        if workspace.read_with(&cx, |view, _| {
            view.history
                .document()
                .imported_latex()
                .unwrap()
                .asset("table.csv")
                .is_some()
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "asset was not added to the import"
        );
        thread::sleep(Duration::from_millis(10));
    }
    std::fs::remove_file(table).unwrap();
    let references_tab = bounds(&mut cx, "references-tab");
    cx.simulate_click(references_tab.center(), Modifiers::default());
    assert!(cx.debug_bounds("reference-manager").is_some());
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert!(view.projects.path.is_none());
            assert!(view.projects.is_dirty(view.history.document()));
            assert_eq!(view.history.document().generate().source, source);
            view.save_document(false, window, cx);
        });
    });
    assert!(app.did_prompt_for_new_path());
    app.simulate_new_path_selection(|_| None);
    wait_for_file_idle(&workspace, &mut cx);
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert!(view.projects.path.is_none());
            assert!(view.projects.is_dirty(view.history.document()));
            view.save_document(false, window, cx);
        });
    });
    app.simulate_new_path_selection(|_| Some(data.path().join("Paper")));
    wait_for_file_idle(&workspace, &mut cx);
    let saved = data.path().join("Paper.lus");
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert_eq!(view.projects.path.as_deref(), Some(saved.as_path()));
            assert!(!view.projects.is_dirty(view.history.document()));
            assert!(view.edit(
                |document| {
                    document.replace_section_source(None, source.replace("article", "report"));
                },
                cx
            ));
            view.save_document(false, window, cx);
        });
    });
    assert!(!app.did_prompt_for_new_path());
    wait_for_file_idle(&workspace, &mut cx);
    let reopened = storage::load_project(&saved).unwrap();
    let bundle = reopened.latex_project.as_ref().unwrap();
    assert_eq!(bundle.main(), "paper.tex");
    assert_eq!(
        bundle.assets().map(|(path, _)| path).collect::<Vec<_>>(),
        ["part.tex", "table.csv"]
    );
    assert_eq!(
        bundle.asset("table.csv").as_deref(),
        Some(&b"x,y\n1,2\n"[..])
    );
    assert_eq!(
        bundle
            .bibtex_files()
            .map(|(path, _)| path)
            .collect::<Vec<_>>(),
        ["sources.bib"]
    );
    assert_eq!(
        reopened.generate().source,
        source.replace("article", "report")
    );
    assert_eq!(std::fs::read_to_string(entry).unwrap(), source);
}

#[gpui::test]
fn library_import_attaches_a_document_copy_and_inserts_a_citation(app: &mut TestAppContext) {
    use crate::{latex_project::MANAGED_BIBTEX, reference_library};

    let data = tempfile::tempdir().unwrap();
    let input = tempfile::tempdir().unwrap();
    let bib = input.path().join("sources.bib");
    let entry = "@book{fixture, author={Ada Example}, title={Local Reference}, year={2026}}";
    let source = format!("% Preserve this comment\r\n{entry}\r\n");
    std::fs::write(&bib, &source).unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    let click = |cx: &mut VisualTestContext, id| {
        let element = bounds(cx, id);
        cx.simulate_click(element.center(), Modifiers::default());
    };
    let wait = |cx: &mut VisualTestContext, id| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            cx.run_until_parked();
            if cx.debug_bounds(id).is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "missing rendered bounds for {id}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    };
    click(&mut cx, "references-tab");
    click(&mut cx, "reference-library");
    // Cold library load does not touch disk; wait for its background task before importing.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !app.did_prompt_for_paths() {
        click(&mut cx, "import-bibtex");
        assert!(Instant::now() < deadline, "the BibTeX picker did not open");
        thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    app.simulate_path_prompt_response(|_| Some(vec![bib.clone()]));
    wait(&mut cx, "reference-entry-0");
    assert_eq!(reference_library::load(data.path()).unwrap(), source);
    assert!(workspace.read_with(&cx, |view, _| {
        view.history.document().latex_project.is_none()
    }));

    click(&mut cx, "reference-entry-0");
    click(&mut cx, "attach-reference");
    click(&mut cx, "reference-document");
    click(&mut cx, "editor-tab");
    click(&mut cx, "section-cite");
    cx.simulate_keystrokes("f i x");
    click(&mut cx, "insert-citation-fixture");
    cx.run_until_parked();
    let saved = data.path().join("Citations.lus");
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert_eq!(
                view.history.document().section_source(None).as_deref(),
                Some(r"\cite{fixture}")
            );
            assert!(!view.trusted);
            let generated = view.history.document().generate().source;
            assert!(generated.contains(r"\addbibresource{references.bib}"));
            assert!(generated.contains(r"\printbibliography"));
            view.save_document(false, window, cx);
        });
    });
    app.simulate_new_path_selection(|_| Some(saved.clone()));
    wait_for_file_idle(&workspace, &mut cx);
    drop(input);
    let reopened = storage::load_project(&saved).unwrap();
    assert_eq!(
        reopened
            .latex_project
            .as_deref()
            .unwrap()
            .bibtex_file(MANAGED_BIBTEX),
        Some(entry.as_bytes())
    );
    assert_eq!(
        reopened.section_source(None).as_deref(),
        Some(r"\cite{fixture}")
    );
    assert_eq!(reference_library::load(data.path()).unwrap(), source);
}

#[gpui::test]
fn external_files_and_asset_rows_drop_at_the_source_caret(app: &mut TestAppContext) {
    use gpui::{ExternalPaths, FileDropEvent};

    let data = tempfile::tempdir().unwrap();
    let input = tempfile::tempdir().unwrap();
    let png = |name| {
        let path = input.path().join(name);
        image::RgbaImage::new(1, 1).save(&path).unwrap();
        path
    };
    let first = png("first.png");
    let second = png("second.png");
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let original = "A line.\né second line.";
    let offset = original.find(" second").unwrap();
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            let mut document = Document::new();
            document.replace_section_source(None, original.into());
            view.replace_document(document, window, cx);
        })
    });
    let tab = bounds(&mut cx, "assets-tab");
    cx.simulate_click(tab.center(), Modifiers::default());
    let panel = bounds(&mut cx, "assets-panel").center();
    cx.simulate_event(FileDropEvent::Entered {
        position: panel,
        paths: ExternalPaths([first].into_iter().collect()),
    });
    cx.simulate_event(FileDropEvent::Submit { position: panel });
    let wait = |cx: &mut VisualTestContext, path| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            cx.run_until_parked();
            if workspace.read_with(cx, |view, _| {
                view.history
                    .document()
                    .latex_project
                    .as_ref()
                    .is_some_and(|bundle| bundle.asset(path).is_some())
            }) {
                break;
            }
            assert!(Instant::now() < deadline, "file was not bundled: {path}");
            thread::sleep(Duration::from_millis(10));
        }
    };
    wait(&mut cx, "first.png");
    start_drag_to_editor(&mut cx, "asset-row-0");
    let caret = cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(
            view.history.document().section_source(None).as_deref(),
            Some(original)
        );
        view.source_editor()
            .read(cx)
            .range_to_bounds(&(offset..offset))
            .unwrap()
    });
    let position = caret.center();
    cx.simulate_mouse_move(position, MouseButton::Left, Modifiers::default());
    cx.update(|_, cx| {
        assert_eq!(
            workspace.read(cx).source_drop_caret(cx),
            Some((position, caret))
        )
    });
    let sidebar = bounds(&mut cx, "sidebar-outline").center();
    cx.simulate_mouse_move(sidebar, MouseButton::Left, Modifiers::default());
    cx.update(|_, cx| assert!(workspace.read(cx).source_drop_caret(cx).is_none()));
    cx.simulate_mouse_move(position, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert!(view.source_drop_caret(cx).is_none());
            assert_eq!(
                view.history.document().section_source(None).unwrap(),
                original.replace(" second", r"\includegraphics{first.png} second")
            );
            view.history_step(false, window, cx);
        })
    });
    cx.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths([second].into_iter().collect()),
    });
    cx.simulate_event(FileDropEvent::Pending { position });
    cx.update(|_, cx| {
        assert_eq!(
            workspace.read(cx).source_drop_caret(cx),
            Some((position, caret))
        )
    });
    cx.simulate_event(FileDropEvent::Submit { position });
    wait(&mut cx, "second.png");
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert!(view.source_drop_caret(cx).is_none());
            assert_eq!(
                view.history.document().section_source(None).unwrap(),
                original.replace(" second", r"\includegraphics{second.png} second")
            );
            view.history_step(false, window, cx);
            assert!(
                view.history
                    .document()
                    .latex_project
                    .as_ref()
                    .unwrap()
                    .asset("second.png")
                    .is_none()
            );
            assert_eq!(
                view.history.document().section_source(None).as_deref(),
                Some(original)
            );
        })
    });
}

#[gpui::test]
fn paste_saved_link_and_drag_attaches_and_cites_at_the_drop_point(app: &mut TestAppContext) {
    use crate::{latex_project::MANAGED_BIBTEX, reference_library};

    let data = tempfile::tempdir().unwrap();
    let source = "@online{story, title={A local story}, url={https://example.com/story}}";
    reference_library::replace(data.path(), "", source).unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let before = "First line.\nUne source é appears here.\nLast line.";
    let offset = before.find(" appears").unwrap();
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            let mut document = Document::new();
            document.replace_section_source(None, before.into());
            view.replace_document(document, window, cx);
            assert_eq!(view.source_editor().read(cx).cursor(), 0);
        });
    });
    let tab = bounds(&mut cx, "references-tab");
    cx.simulate_click(tab.center(), Modifiers::default());
    app.write_to_clipboard(gpui::ClipboardItem::new_string(
        "https://example.com/story?utm_source=newsletter#heading".into(),
    ));
    bounds(&mut cx, "reference-link");
    cx.simulate_keystrokes(&primary_key("v"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while cx.debug_bounds("reference-entry-0").is_none() {
        assert!(
            Instant::now() < deadline,
            "pasting the saved URL did not reveal the library row"
        );
        thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    start_drag_to_editor(&mut cx, "reference-entry-0");
    let drop = cx.update(|_, cx| {
        workspace
            .read(cx)
            .source_editor()
            .read(cx)
            .range_to_bounds(&(offset..offset))
            .unwrap()
            .center()
    });
    cx.simulate_mouse_move(drop, MouseButton::Left, Modifiers::default());
    cx.update(|_, cx| {
        let (_, caret) = workspace
            .read(cx)
            .source_drop_caret(cx)
            .expect("reference drop caret");
        assert_eq!(caret.center(), drop);
    });
    cx.simulate_mouse_up(drop, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let expected = before.replace(" appears", r"\cite{story} appears");
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert_eq!(
                view.history.document().section_source(None).as_deref(),
                Some(expected.as_str())
            );
            let bundle = view.history.document().latex_project.as_ref().unwrap();
            assert_eq!(bundle.bibtex_file(MANAGED_BIBTEX), Some(source.as_bytes()));
            view.history_step(false, window, cx);
            assert_eq!(
                view.history.document().section_source(None).as_deref(),
                Some(before)
            );
            assert!(view.history.document().latex_project.is_none());
            view.history_step(true, window, cx);
            assert_eq!(
                view.history.document().section_source(None).as_deref(),
                Some(expected.as_str())
            );
            assert!(view.history.document().latex_project.is_some());
        })
    });
    click(&mut cx, "references-tab");
    start_drag_to_editor(&mut cx, "reference-entry-0");
    let source_area = bounds(&mut cx, "section-source");
    let line_end = before.find('\n').unwrap();
    let y = cx.update(|_, cx| {
        workspace
            .read(cx)
            .source_editor()
            .read(cx)
            .range_to_bounds(&(line_end..line_end))
            .unwrap()
            .center()
            .y
    });
    let whitespace = point(source_area.right() - px(18.), y);
    cx.simulate_mouse_move(whitespace, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(whitespace, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(
            document.section_source(None).unwrap(),
            expected.replace("First line.", r"First line.\cite{story}")
        );
        assert_eq!(
            document
                .latex_project
                .as_ref()
                .unwrap()
                .bibtex_file(MANAGED_BIBTEX),
            Some(source.as_bytes())
        );
    });
    assert_eq!(reference_library::load(data.path()).unwrap(), source);
}

#[gpui::test]
#[ignore = "requires rtex 0.0.9 and TeX Live with BibLaTeX and Biber"]
fn first_literal_citation_restarts_running_preview_without_a_prompt(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    crate::reference_library::replace(data.path(), "", r"@online{story, title={A local story}, organization={News Desk}, url={https://example.com/story}}
@book{raw, title={\textit{Needs trust}}}").unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            let mut document = Document::new();
            document.replace_section_source(None, "A cited story.".into());
            // A second page can appear only after Biber resolves and prints the entry.
            document.preamble = r"\AtEveryBibitem{\global\let\FixturePrinted\relax}
\AtEndDocument{\ifdefined\FixturePrinted\newpage Bibliography printed.\fi}"
                .into();
            view.replace_document(document, window, cx);
            view.trusted = true;
            view.request_live_preview(window, cx);
        })
    });
    wait_for_frame(&workspace, &mut cx, 0);
    let tab = bounds(&mut cx, "references-tab");
    cx.simulate_click(tab.center(), Modifiers::default());
    let library = bounds(&mut cx, "reference-library");
    cx.simulate_click(library.center(), Modifiers::default());
    let deadline = Instant::now() + Duration::from_secs(5);
    while cx.debug_bounds("reference-entry-1").is_none() {
        assert!(Instant::now() < deadline, "library rows did not load");
        thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }

    start_drag_to_editor(&mut cx, "reference-entry-0");
    drop_on_row(&mut cx, "section-source", 0.1);
    assert!(!app.has_pending_prompt());
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(view.trusted);
        assert!(
            view.flight.borrow().is_some(),
            "attaching a literal entry paused preview"
        );
        assert!(
            view.history
                .document()
                .generate()
                .source
                .contains(r"\cite{story}")
        );
    });
    wait_for_preview_frame(&workspace, &mut cx, 1, |frame| {
        matches!(
            frame.timing,
            Timing::Layout {
                converged: true,
                ..
            }
        ) && frame.pages.len() == 2
    });

    click(&mut cx, "references-tab");
    start_drag_to_editor(&mut cx, "reference-entry-1");
    drop_on_row(&mut cx, "section-source", 0.1);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(!view.trusted);
        assert!(
            view.flight.borrow().is_none(),
            "raw BibTeX reached the running worker"
        );
        assert!(
            view.history
                .document()
                .generate()
                .source
                .contains(r"\cite{raw}")
        );
    });
}

#[gpui::test]
fn imported_outline_selects_and_edits_nested_source(app: &mut TestAppContext) {
    let input = tempfile::tempdir().unwrap();
    std::fs::write(
        input.path().join("main.tex"),
        "\\documentclass{article}\n\\begin{document}\n\\input{methods}\n\\end{document}",
    )
    .unwrap();
    std::fs::write(
        input.path().join("methods.tex"),
        "\\section{Methods}\nParent text.\n\\subsection{Data}\nNested text.",
    )
    .unwrap();
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    cx.update(|window, cx| workspace.update(cx, |view, cx| view.import_latex_project(window, cx)));
    app.simulate_path_prompt_response(|_| Some(vec![input.path().to_path_buf()]));
    wait_for_file_idle(&workspace, &mut cx);
    decline_preview(app, &workspace, &mut cx);
    click(&mut cx, "settings-tab");
    assert!(cx.debug_bounds("imported-layout-notice").is_some());
    assert!(cx.debug_bounds("page-preset").is_none());
    click(&mut cx, "settings-open-source");
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.selected_section(), None);
        assert!(
            view.source_editor()
                .read(cx)
                .value()
                .contains(r"\documentclass{article}")
        );
    });

    click(&mut cx, "outline-heading-1");
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(
            view.section_name_input().read(cx).text().to_string(),
            "Methods"
        );
        assert_eq!(
            view.source_editor().read(cx).text().to_string().trim(),
            "Parent text."
        );
    });
    let nested = bounds(&mut cx, "outline-heading-3");
    cx.simulate_click(nested.center(), Modifiers::default());
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(
            view.section_name_input().read(cx).text().to_string(),
            "Data"
        );
        assert_eq!(
            view.source_editor().read(cx).text().to_string().trim(),
            "Nested text."
        );
    });
    cx.simulate_input("Edited");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let generated = workspace.read(cx).history.document().generate().source;
        assert!(generated.contains("Edited"));
        assert!(generated.contains(r"\subsection{Data}"));
        assert!(generated.ends_with(r"\end{document}"));
    });
    click(&mut cx, "search-outline");
    cx.simulate_input("main.tex");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(cx.debug_bounds("outline-search-root").is_some());
    cx.simulate_keystrokes("enter");
    assert!(cx.debug_bounds("outline-search").is_none());
    cx.update(|_, cx| assert_eq!(workspace.read(cx).selected_section(), None));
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
    stop_automatic_preview(app, &workspace, &mut cx);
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
    stop_automatic_preview(app, &workspace, &mut cx);
    let first_session = cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert_eq!(view.history.document().id, first.id);
            assert!(!view.receive_for(old_session, frame_update(), window, cx));
            assert!(
                view.frame
                    .as_ref()
                    .is_none_or(|frame| !frame.pages.is_empty())
            );
            let session = view.session;
            view.open_recent(second_path.clone(), window, cx);
            session
        })
    });
    wait_for_file_idle(&workspace, &mut cx);
    stop_automatic_preview(app, &workspace, &mut cx);
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert_eq!(view.history.document().id, second.id);
            assert_eq!(view.source_revision, 0);
            assert!(view.target == EditTarget::Body);
            assert!(!view.receive_for(first_session, frame_update(), window, cx));
            assert!(
                view.frame
                    .as_ref()
                    .is_none_or(|frame| !frame.pages.is_empty())
            );
        })
    });
}

#[gpui::test]
fn opening_a_recovery_draft_requests_live_preview(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let mut document = Document::new();
    document.title = "Recovered draft".into();
    storage::RecoveryStore::open(data.path())
        .unwrap()
        .write_recovery(&document, None, 1)
        .unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.recover_document(document.id, window, cx)
        });
    });
    wait_for_file_idle(&workspace, &mut cx);
    decline_preview(app, &workspace, &mut cx);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().title, document.title);
        assert!(view.projects.path.is_none());
    });
}

#[gpui::test]
#[ignore = "requires provisioned LuaLaTeX for PDF export"]
fn real_structured_workspace_exports_latex_and_pdf(app: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(app, px(1200.), data.path());
    let source = cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            let mut document = view.history.document().clone();
            document.blocks[0].marks.push(Mark {
                range: 0..12,
                style: TextStyle::Bold,
            });
            document.blocks[0].marks.push(Mark {
                range: 8..20,
                style: TextStyle::Italic,
            });
            document.blocks.extend([
                Block {
                    text: "file_name".into(),
                    marks: vec![Mark {
                        range: 0..9,
                        style: TextStyle::Code,
                    }],
                    ..Block::new(BlockKind::BulletItem)
                },
                Block {
                    text: "Second bullet".into(),
                    ..Block::new(BlockKind::BulletItem)
                },
                Block {
                    text: "Numbered item".into(),
                    ..Block::new(BlockKind::NumberedItem)
                },
            ]);
            let source = document.generate().source;
            assert!(source.contains(r"\texttt{file\_name}"));
            assert!(source.contains(r"\begin{itemize}"));
            assert!(source.contains(r"\begin{enumerate}"));
            view.replace_document(document, window, cx);
            source
        })
    });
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

fn stop_automatic_preview(
    app: &TestAppContext,
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) {
    assert!(!app.has_pending_prompt());
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            assert!(view.trusted);
            let running = view.flight.borrow().is_some();
            if running {
                view.toggle_live(window, cx);
            }
        });
    });
}

fn decline_preview(
    app: &TestAppContext,
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) {
    assert!(app.has_pending_prompt(), "expected a preview trust prompt");
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(view.trust_pending);
        assert!(!view.trusted);
        assert!(view.flight.borrow().is_none());
    });
    app.simulate_prompt_answer("Cancel");
    wait_for(workspace, cx, |view| !view.trust_pending);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(!view.trusted);
        assert!(view.flight.borrow().is_none());
    });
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

fn drag_divider(cx: &mut VisualTestContext, right_pane: &'static str, from: f32, delta: f32) {
    let pane = bounds(cx, right_pane);
    let boundary = pane.left();
    let y = pane.center().y;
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
