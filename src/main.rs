#[cfg(target_os = "macos")]
mod dock_icon;
mod engine;
mod pdf;
mod preview;
mod render;
mod theme;
mod workspace;

use gpui_kit::{
    AppContext as _, Bounds, KeyBinding, Menu, MenuItem, QuitMode, WindowBounds, WindowOptions,
    actions, assets::Assets, component::TitleBar, px, size,
};

actions!(lustrine, [CloseWindow, Quit]);

fn main() {
    gpui_kit::application().with_assets(Assets).run(|cx| {
        #[cfg(target_os = "macos")]
        dock_icon::set_unbundled_icon();

        gpui_kit::init(cx);
        theme::apply(cx);
        cx.set_quit_mode(QuitMode::LastWindowClosed);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &CloseWindow, cx| {
            if let Some(window) = cx.active_window() {
                let _ = window.update(cx, |_, window, _| window.remove_window());
            }
        });
        let (quit, close) = if cfg!(target_os = "macos") {
            ("cmd-q", "cmd-w")
        } else {
            ("ctrl-q", "ctrl-w")
        };
        cx.bind_keys([
            KeyBinding::new(quit, Quit, None),
            KeyBinding::new(close, CloseWindow, None),
        ]);
        cx.set_menus([
            Menu::new("Lustrine").items([MenuItem::action("Quit Lustrine", Quit)]),
            Menu::new("File").items([MenuItem::action("Close Window", CloseWindow)]),
        ]);

        let mut options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1200.), px(760.)),
                cx,
            ))),
            window_min_size: Some(size(px(860.), px(540.))),
            ..TitleBar::window_options()
        };
        if let Some(titlebar) = &mut options.titlebar {
            titlebar.title = Some("Lustrine".into());
        }

        match gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| workspace::Workspace::new(window, cx))
        }) {
            Ok(_) => cx.activate(true),
            Err(error) => {
                eprintln!("Lustrine could not open its main window: {error:#}");
                cx.quit();
            }
        }
    });
}
