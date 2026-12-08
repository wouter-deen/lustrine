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
fn live_button_renders_two_pages_and_follows_an_edit(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let (workspace, mut cx) = open_workspace(cx, px(1200.));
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
    let document = bounds(&mut cx, "scratch-document");
    cx.simulate_click(document.center(), Modifiers::default());
    cx.simulate_input("% Review edit\n");
    wait_for_frame(&workspace, &mut cx, 1);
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
