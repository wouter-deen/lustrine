use gpui::{
    AppContext as _, Bounds, Entity, Focusable as _, Modifiers, MouseButton, Pixels,
    TestAppContext, VisualTestContext, WindowBounds, WindowOptions, point, px, size,
};

use super::Workspace;

fn open_workspace(cx: &TestAppContext, width: Pixels) -> (Entity<Workspace>, VisualTestContext) {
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
            |window, cx| cx.new(|cx| Workspace::new(window, cx)),
        )
        .expect("open workspace")
    });
    let visual = VisualTestContext::from_window(window, cx);
    visual.run_until_parked();
    (workspace, visual)
}

#[gpui::test]
#[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
fn typeset_button_renders_sample_and_marks_it_stale_after_editing(cx: &mut TestAppContext) {
    let (workspace, mut cx) = open_workspace(cx, px(1200.));
    let button = bounds(&mut cx, "typeset-control");
    cx.simulate_click(button.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|_, cx| {
        let workspace = workspace.read(cx);
        assert!(
            matches!(workspace.preview, super::Preview::Ready { total: 1, .. }),
            "{}",
            workspace.preview_status()
        );
    });
    let document = bounds(&mut cx, "scratch-document");
    cx.simulate_click(document.center(), Modifiers::default());
    cx.simulate_input("% Review edit\n");
    cx.update(|_, cx| assert!(workspace.read(cx).source_changed));
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing rendered bounds for {selector}"))
}

#[gpui::test]
fn sidebar_document_focuses_the_draft_and_toggling_preserves_text(cx: &mut TestAppContext) {
    let (workspace, mut cx) = open_workspace(cx, px(1200.));
    cx.update(|window, cx| {
        let draft = workspace.read(cx).draft.clone();
        draft.update(cx, |draft, cx| draft.set_value("", window, cx));
    });
    let document = bounds(&mut cx, "scratch-document");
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
    let (_, mut cx) = open_workspace(cx, px(1200.));
    let editor = bounds(&mut cx, "editor-pane");
    let preview = bounds(&mut cx, "preview-pane");
    drag_divider(&mut cx, -2., 96.);
    assert!(bounds(&mut cx, "editor-pane").size.width > editor.size.width);
    assert!(bounds(&mut cx, "preview-pane").size.width < preview.size.width);
}

#[gpui::test]
fn narrow_window_keeps_both_panes_visible(cx: &mut TestAppContext) {
    let width = px(860.);
    let (_, mut cx) = open_workspace(cx, px(1200.));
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
