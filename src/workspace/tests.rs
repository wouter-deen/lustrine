use std::{
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use gpui::{
    AppContext as _, Bounds, Entity, EntityInputHandler as _, Focusable as _, Modifiers,
    MouseButton, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, WindowBounds,
    WindowOptions, point, px, size,
};

use super::{EditTarget, Projects, Workspace};
use crate::{
    document::{Block, BlockKind, Document, Mark, TextStyle},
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
        let editor = workspace.read(cx).block_input(0).unwrap().clone();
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
    cx.update(|_, cx| {
        let editor = workspace.read(cx).block_input(0).unwrap().clone();
        let value = editor.read(cx).value();
        let start = value.find("precise").unwrap();
        editor.update(cx, |input, cx| {
            input.set_selected_range(start..start + "precise".len(), cx)
        });
        crate::workspace::bind_writing_keys(cx);
    });
    cx.simulate_keystrokes(&primary_key("b"));
    wait_for_frame(&workspace, &mut cx, 2);
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert!(view.source().text.contains(r"\textbf{precise}"));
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

fn make_blank_project(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.new_project(window, cx));
    });
    wait_for_file_idle(workspace, cx);
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert!(document.title.is_empty());
        assert_eq!(document.blocks.len(), 1);
        assert_eq!(document.blocks[0].kind, BlockKind::Paragraph);
        assert!(document.blocks[0].text.is_empty());
        assert!(workspace.read(cx).body_value().is_empty());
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
fn sidebar_document_focuses_the_first_editor_and_toggling_preserves_text(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    let document = bounds(&mut cx, "current-document");
    cx.simulate_click(document.center(), Modifiers::default());
    cx.update(|window, cx| {
        let editor = workspace.read(cx).block_input(0).unwrap().read(cx);
        assert!(editor.focus_handle(cx).is_focused(window));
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
        assert_eq!(workspace.body_value(), "Coverage text");
        assert_eq!(workspace.history.document().blocks[0].text, "Coverage text");
    });
}

#[gpui::test]
fn native_block_editors_are_independent_and_stacked_in_document_order(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    let mut document = Document::new();
    document.blocks[0].text = "first block".into();
    document.blocks.push(Block::new(BlockKind::Paragraph));
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.replace_document(document.clone(), window, cx)
        })
    });
    cx.run_until_parked();

    let first_card = bounds(&mut cx, "writing-block-0");
    let first_label = bounds(&mut cx, "writing-block-label-0");
    let first_editor_bounds = bounds(&mut cx, "writing-block-editor-0");
    let second_card = bounds(&mut cx, "writing-block-1");
    let second_label = bounds(&mut cx, "writing-block-label-1");
    let second_editor_bounds = bounds(&mut cx, "writing-block-editor-1");
    assert!(first_card.bottom() <= second_card.top());
    assert!(first_label.top() >= first_card.top());
    assert!(first_label.bottom() <= first_editor_bounds.top());
    assert!(first_editor_bounds.top() >= first_card.top());
    assert!(second_label.top() >= second_card.top());
    assert!(second_label.bottom() <= second_editor_bounds.top());
    assert!(second_editor_bounds.top() >= second_card.top());

    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_ne!(view.block_input(0), view.block_input(1));
    });
    cx.simulate_click(second_editor_bounds.center(), Modifiers::default());
    cx.simulate_input("second only");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let blocks = &workspace.read(cx).history.document().blocks;
        assert_eq!(blocks[0].text, "first block");
        assert_eq!(blocks[1].text, "second only");
    });
}

#[gpui::test]
fn sidebar_adds_and_navigates_nested_sections_under_the_document(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    for (index, name) in ["Methods", "Procedure", "Materials"]
        .into_iter()
        .enumerate()
    {
        let add = bounds(&mut cx, "add-section-child");
        cx.simulate_click(add.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let editor = workspace.read(cx).block_input(index).unwrap().read(cx);
            assert!(editor.focus_handle(cx).is_focused(window));
        });
        cx.simulate_input(name);
        cx.run_until_parked();
    }
    let section = bounds(&mut cx, "section-label-1");
    let subsection = bounds(&mut cx, "section-label-2");
    let subsubsection = bounds(&mut cx, "section-label-3");
    assert!(section.left() < subsection.left() && subsection.left() < subsubsection.left());
    assert!(section.top() < subsection.top() && subsection.top() < subsubsection.top());
    let root = bounds(&mut cx, "current-document");
    cx.simulate_click(root.center(), Modifiers::default());
    let add = bounds(&mut cx, "add-section-child");
    cx.simulate_click(add.center(), Modifiers::default());
    cx.simulate_input("Results");
    cx.run_until_parked();
    let sibling = bounds(&mut cx, "section-label-4");
    assert_eq!(sibling.left(), section.left());
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(
            document
                .blocks
                .iter()
                .map(|block| (block.kind, block.text.as_str()))
                .collect::<Vec<_>>(),
            [
                (BlockKind::Heading, "Methods"),
                (BlockKind::Subheading, "Procedure"),
                (BlockKind::Subsubheading, "Materials"),
                (BlockKind::Heading, "Results"),
            ]
        );
    });
    let subsubsection = bounds(&mut cx, "section-label-3");
    cx.simulate_click(subsubsection.center(), Modifiers::default());
    cx.update(|window, cx| {
        assert!(
            workspace
                .read(cx)
                .block_input(2)
                .unwrap()
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        )
    });
}

#[gpui::test]
fn block_list_scrollbar_stays_in_the_viewport_and_the_editors_have_gutters(
    cx: &mut TestAppContext,
) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    let mut document = Document::new();
    document.blocks = (0..20)
        .map(|index| Block {
            text: format!("Block {}", index + 1),
            ..Block::new(BlockKind::Paragraph)
        })
        .collect();
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.replace_document(document, window, cx))
    });
    let toggle = bounds(&mut cx, "sidebar-toggle");
    cx.simulate_click(toggle.center(), Modifiers::default());
    cx.run_until_parked();
    let viewport = bounds(&mut cx, "writing-viewport");
    assert_eq!(viewport, bounds(&mut cx, "scrollbar-overlay"));
    let card = bounds(&mut cx, "writing-block-0");
    cx.update(|_, cx| {
        assert!(
            workspace
                .read(cx)
                .block_input(0)
                .unwrap()
                .read(cx)
                .text_origin_offset()
                .unwrap()
                > px(0.)
        )
    });
    cx.simulate_event(ScrollEvent {
        position: point(viewport.left() + px(4.), viewport.center().y),
        delta: ScrollDelta::Lines(point(0., -3.)),
        ..Default::default()
    });
    cx.run_until_parked();
    assert_eq!(viewport, bounds(&mut cx, "scrollbar-overlay"));
    assert!(bounds(&mut cx, "writing-block-0").top() < card.top());
}

#[gpui::test]
fn a_wrapped_block_grows_before_the_next_card(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1000.), data.path());
    let mut document = Document::new();
    document.blocks[0].text = "First".into();
    document.blocks.push(Block {
        text: "Following heading".into(),
        ..Block::new(BlockKind::Heading)
    });
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| view.replace_document(document, window, cx))
    });
    let before = bounds(&mut cx, "writing-block-1").top();
    focus_body(&mut cx);
    let first = cx.update(|_, cx| workspace.read(cx).block_input(0).unwrap().clone());
    cx.update(|window, cx| {
        first.update(cx, |input, cx| {
            input.replace("wrapped writing across the card ".repeat(12), window, cx)
        })
    });
    cx.run_until_parked();
    let first_box = bounds(&mut cx, "writing-block-0");
    let following = bounds(&mut cx, "writing-block-1");
    assert!(following.top() > before);
    assert!(first_box.bottom() <= following.top());
    cx.update(|_, cx| assert!(first.read(cx).display_map().display_row_count() > 1));
}

#[gpui::test]
fn body_keyboard_selection_clipboard_and_unicode_editing_follow_the_projection(
    cx: &mut TestAppContext,
) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);

    cx.simulate_input("alpha");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("beta");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("gamma");
    cx.run_until_parked();

    let first_editor = cx.update(|_, cx| workspace.read(cx).block_input(0).unwrap().clone());
    cx.update(|window, cx| {
        first_editor.update(cx, |input, cx| {
            input.set_selected_range(2..2, cx);
            input.focus(window, cx);
        });
    });
    cx.simulate_keystrokes(
        "shift-right shift-right shift-right shift-right shift-right shift-right",
    );
    cx.update(|_, cx| assert_eq!(workspace.read(cx).body_selection(cx), 2..8));

    cx.simulate_keystrokes(&primary_key("c"));
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("pha\nbe")
    );
    cx.simulate_keystrokes(&primary_key("x"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(
            document
                .blocks
                .iter()
                .map(|block| block.text.as_str())
                .collect::<Vec<_>>(),
            ["alta", "gamma"]
        );
        assert_eq!(workspace.read(cx).body_selection(cx), 2..2);
    });
    cx.simulate_keystrokes(&primary_key("v"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(
            document
                .blocks
                .iter()
                .map(|block| block.text.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "beta", "gamma"]
        );
    });

    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input("aé🦀b");
    let editor = cx.update(|_, cx| workspace.read(cx).block_input(0).unwrap().clone());
    cx.update(|_, cx| {
        editor.update(cx, |input, cx| input.set_selected_range(1..1, cx));
    });
    cx.simulate_keystrokes("right");
    cx.update(|_, cx| assert_eq!(editor.read(cx).cursor(), "aé".len()));
    cx.simulate_keystrokes("right");
    cx.update(|_, cx| assert_eq!(editor.read(cx).cursor(), "aé🦀".len()));
    cx.simulate_keystrokes("backspace");
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(workspace.read(cx).history.document().blocks[0].text, "aéb");
        assert_eq!(editor.read(cx).cursor(), "aé".len());
    });
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(workspace.read(cx).history.document().blocks[0].text, "aé");
        assert_eq!(editor.read(cx).cursor(), "aé".len());
    });
}

#[gpui::test]
fn slash_commands_and_bold_shortcut_update_structured_writing(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input("/");
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(document.blocks[0].kind, BlockKind::Heading);
        assert!(document.blocks[0].text.is_empty());
    });

    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input("bold me");
    let editor = cx.update(|_, cx| workspace.read(cx).block_input(0).unwrap().clone());
    cx.update(|_, cx| {
        editor.update(cx, |input, cx| input.set_selected_range(0..4, cx));
        crate::workspace::bind_writing_keys(cx);
    });
    cx.simulate_keystrokes(&primary_key("b"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let block = &workspace.read(cx).history.document().blocks[0];
        assert_eq!(block.text, "bold me");
        assert_eq!(block.marks.len(), 1);
        assert_eq!(block.marks[0].range, 0..4);
        assert_eq!(block.marks[0].style, TextStyle::Bold);
        assert_eq!(editor.read(cx).selected_range(), 0..4);
    });
}

#[gpui::test]
fn writing_and_structural_edits_share_keyboard_undo_redo(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input("draft");
    cx.run_until_parked();

    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.add_block(BlockKind::Equation, window, cx)
        });
    });
    let equation_editor = cx.update(|_, cx| workspace.read(cx).block_input(1).unwrap().clone());
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(document.blocks.len(), 2);
        assert_eq!(document.blocks[0].text, "draft");
        assert_eq!(document.blocks[1].kind, BlockKind::Equation);
        assert!(document.blocks[1].text.is_empty());
        assert_eq!(equation_editor.read(cx).selected_range(), 0..0);
    });

    cx.simulate_keystrokes(&primary_key("z"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(document.blocks.len(), 1);
        assert_eq!(document.blocks[0].text, "draft");
        assert_eq!(workspace.read(cx).body_selection(cx), 5..5);
    });
    cx.simulate_keystrokes(&primary_key("z"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(document.blocks.len(), 1);
        assert!(document.blocks[0].text.is_empty());
        assert_eq!(workspace.read(cx).body_selection(cx), 0..0);
    });

    cx.simulate_keystrokes(redo_key());
    cx.run_until_parked();
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(document.blocks[0].text, "draft");
        assert_eq!(workspace.read(cx).body_selection(cx), 5..5);
    });
    cx.simulate_keystrokes(redo_key());
    cx.run_until_parked();
    cx.update(|_, cx| {
        let document = workspace.read(cx).history.document();
        assert_eq!(document.blocks.len(), 2);
        assert_eq!(document.blocks[1].kind, BlockKind::Equation);
        assert_eq!(
            workspace.read(cx).block_input(1).unwrap().read(cx).cursor(),
            0
        );
    });
}

#[gpui::test]
fn typing_runs_group_while_heading_moves_keep_identity_and_outline_navigation(
    cx: &mut TestAppContext,
) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    for key in ["a", "b", "c"] {
        cx.simulate_input(key);
    }
    cx.simulate_keystrokes(&primary_key("z"));
    cx.update(|_, cx| {
        assert!(
            workspace.read(cx).history.document().blocks[0]
                .text
                .is_empty()
        )
    });
    cx.simulate_keystrokes(redo_key());
    cx.simulate_keystrokes("enter");
    cx.simulate_input("/");
    let heading_command = bounds(&mut cx, "slash-command-1");
    cx.simulate_click(heading_command.center(), Modifiers::default());
    cx.simulate_input("Section");
    let (heading, heading_editor) = cx.update(|_, cx| {
        crate::workspace::bind_writing_keys(cx);
        let view = workspace.read(cx);
        assert_eq!(view.history.document().blocks[1].kind, BlockKind::Heading);
        assert_eq!(view.history.document().blocks[1].text, "Section");
        (
            view.history.document().blocks[1].id,
            view.block_input(1).unwrap().clone(),
        )
    });
    cx.simulate_keystrokes("alt-shift-up");
    cx.update(|_, cx| {
        let blocks = &workspace.read(cx).history.document().blocks;
        assert_eq!(blocks[0].id, heading);
        assert_eq!(blocks[0].text, "Section");
        assert_eq!(blocks[1].text, "abc");
        assert_eq!(heading_editor.read(cx).cursor(), "Section".len());
    });
    let entry = bounds(&mut cx, "outline-heading-0");
    cx.simulate_click(entry.center(), Modifiers::default());
    cx.update(|window, cx| {
        assert_eq!(heading_editor.read(cx).selected_range(), 0..0);
        assert!(heading_editor.read(cx).focus_handle(cx).is_focused(window));
    });
}

#[gpui::test]
fn composing_unicode_preserves_untouched_semantic_blocks(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    let mut document = Document::new();
    document.blocks[0].text = "aaaa".into();
    document.blocks.extend([
        Block {
            text: "A section".into(),
            marks: vec![Mark {
                range: 2..9,
                style: TextStyle::Italic,
            }],
            ..Block::new(BlockKind::Heading)
        },
        Block {
            text: "x^2".into(),
            ..Block::new(BlockKind::Equation)
        },
    ]);
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.replace_document(document.clone(), window, cx)
        })
    });
    focus_body(&mut cx);
    let editor = cx.update(|_, cx| workspace.read(cx).block_input(0).unwrap().clone());
    cx.update(|_, cx| editor.update(cx, |input, cx| input.set_selected_range(1..1, cx)));
    cx.update(|window, cx| {
        editor.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "a", None, window, cx);
        })
    });
    cx.update(|_, cx| assert_eq!(*workspace.read(cx).history.document(), document));
    cx.update(|window, cx| {
        editor.update(cx, |input, cx| {
            input.replace_text_in_range(None, "あ", window, cx);
        })
    });
    cx.update(|_, cx| {
        let current = workspace.read(cx).history.document();
        assert_eq!(current.blocks[0].text, "aあaaa");
        assert_eq!(current.blocks[1..], document.blocks[1..]);
        assert_eq!(editor.read(cx).cursor(), "aあ".len());
    });
    cx.simulate_keystrokes(&primary_key("z"));
    cx.update(|_, cx| {
        assert_eq!(*workspace.read(cx).history.document(), document);
        assert_eq!(editor.read(cx).selected_range(), 1..1);
    });
}

#[gpui::test]
fn replacing_all_blocks_with_prose_does_not_preserve_raw_latex_trust(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    let mut document = Document::new();
    document.blocks[0].text = "para".into();
    document.blocks.push(Block {
        text: "x".into(),
        ..Block::new(BlockKind::RawLatex)
    });
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.replace_document(document.clone(), window, cx)
        })
    });
    focus_body(&mut cx);
    // Native Editor composition is local to one block. Exercise the former
    // whole-body trust boundary through cross-editor select-all and paste.
    cx.simulate_keystrokes(&primary_key("a"));
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
        "para\n\\emph{new}".to_string(),
    ));
    cx.simulate_keystrokes(&primary_key("v"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().blocks[1].kind, BlockKind::Paragraph);
        assert_eq!(view.history.document().blocks[1].text, r"\emph{new}");
        assert_eq!(view.body_value(), "para\n\\emph{new}");
        assert!(view.source().text.contains(r"\textbackslash{}emph\{new\}"));
    });
}

#[gpui::test]
fn ime_replacing_a_cross_card_selection_keeps_new_prose_escaped(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    let mut document = Document::new();
    document.blocks[0].text = "para".into();
    document.blocks.push(Block {
        text: "x".into(),
        ..Block::new(BlockKind::RawLatex)
    });
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.replace_document(document.clone(), window, cx)
        })
    });
    focus_body(&mut cx);
    cx.simulate_keystrokes(&primary_key("a"));
    let editor = cx.update(|_, cx| workspace.read(cx).block_input(1).unwrap().clone());
    cx.update(|window, cx| {
        editor.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "x", None, window, cx)
        })
    });
    cx.update(|_, cx| assert_eq!(*workspace.read(cx).history.document(), document));
    cx.update(|window, cx| {
        editor.update(cx, |input, cx| {
            input.replace_text_in_range(None, r"\emph{new}", window, cx)
        })
    });
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(view.history.document().blocks.len(), 1);
        assert_eq!(view.history.document().blocks[0].kind, BlockKind::Paragraph);
        assert!(view.source().text.contains(r"\textbackslash{}emph\{new\}"));
    });
}

#[gpui::test]
fn oversized_paste_leaves_the_document_and_selection_unchanged(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input("keep this");
    cx.simulate_keystrokes(&primary_key("a"));
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
        "\n".repeat(crate::document::MAX_BLOCKS),
    ));
    cx.simulate_keystrokes(&primary_key("v"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(
            workspace.read(cx).history.document().blocks[0].text,
            "keep this"
        );
        assert_eq!(workspace.read(cx).body_selection(cx), 0..9);
        assert!(
            workspace
                .read(cx)
                .projects
                .notice
                .as_deref()
                .is_some_and(|notice| notice.contains("4,096 lines"))
        );
    });
}

#[gpui::test]
fn writing_does_not_join_prose_and_equations(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    let mut document = Document::new();
    document.blocks[0].text = "Prose".into();
    document.blocks.push(Block {
        text: "x^2".into(),
        ..Block::new(BlockKind::Equation)
    });
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.replace_document(document.clone(), window, cx)
        })
    });
    let equation_editor = cx.update(|_, cx| workspace.read(cx).block_input(1).unwrap().clone());
    cx.update(|_, cx| equation_editor.update(cx, |input, cx| input.set_selected_range(0..0, cx)));
    let equation_bounds = bounds(&mut cx, "writing-block-editor-1");
    cx.simulate_click(equation_bounds.center(), Modifiers::default());
    cx.update(|_, cx| equation_editor.update(cx, |input, cx| input.set_selected_range(0..0, cx)));
    cx.simulate_keystrokes("backspace");
    cx.update(|_, cx| {
        let view = workspace.read(cx);
        assert_eq!(*view.history.document(), document);
        assert!(!view.history.can_undo());
        assert_eq!(view.body_value(), "Prose\nx^2");
        assert_eq!(equation_editor.read(cx).value(), "x^2");
        assert_eq!(equation_editor.read(cx).selected_range(), 0..0);
    });
}

#[gpui::test]
fn undo_restores_caret_and_reversed_selection_instead_of_deleted_range(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (workspace, mut cx) = open_workspace(cx, px(1200.), data.path());
    make_blank_project(&workspace, &mut cx);
    focus_body(&mut cx);
    cx.simulate_input("ab");
    cx.simulate_keystrokes("backspace");
    cx.simulate_keystrokes(&primary_key("z"));
    let editor = cx.update(|_, cx| workspace.read(cx).block_input(0).unwrap().clone());
    cx.update(|_, cx| {
        assert_eq!(editor.read(cx).value(), "ab");
        assert_eq!(editor.read(cx).selected_range(), 2..2);
    });
    cx.simulate_keystrokes(redo_key());
    cx.update(|_, cx| assert_eq!(editor.read(cx).selected_range(), 1..1));
    cx.update(|_, cx| {
        editor.update(cx, |input, cx| {
            input.set_selected_range_with_direction(0..1, true, cx)
        })
    });
    cx.simulate_input("z");
    cx.simulate_keystrokes(&primary_key("z"));
    cx.update(|_, cx| {
        assert_eq!(editor.read(cx).value(), "a");
        assert_eq!(editor.read(cx).selected_range(), 0..1);
        assert!(editor.read(cx).is_selection_reversed());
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
    let editor = cx.update(|_, cx| workspace.read(cx).block_input(0).unwrap().clone());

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
        assert_eq!(view.block_input(0), Some(&editor));
        assert!(editor.read(cx).focus_handle(cx).is_focused(window));
        assert_eq!(
            view.history.document().blocks[0].text,
            "Saved snapshot plus later edits"
        );
    });
    assert_eq!(storage::load_project(&path).unwrap(), original);
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.replace_all("", window, cx)));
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
        assert_eq!(view.block_input(0), Some(&editor));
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
        let editor = workspace.read(cx).block_input(1).unwrap().clone();
        assert_eq!(editor.read(cx).cursor(), 0);
        editor.update(cx, |editor, cx| editor.replace(r"x^2 + 1", window, cx));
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
            assert!(view.target == EditTarget::Body);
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
