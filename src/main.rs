mod bibtex;
#[cfg(target_os = "macos")]
mod dock_icon;
mod document;
mod doi;
mod engine;
mod export;
mod latex_project;
mod package_options;
mod pdf;
mod preview;
mod reference_library;
mod reference_link;
mod render;
mod storage;
mod web_fetch;
mod web_metadata;

mod workspace;

use gpui_kit::{
    Action, AnyWindowHandle, App, AppContext as _, Bounds, Context, Global, Hsla, KeyBinding, Menu,
    MenuItem, QuitMode, WeakEntity, Window, WindowBounds, WindowOptions, actions,
    assets::Assets,
    component::{Theme, TitleBar},
    px, rgb, size,
};

use workspace::Workspace;

actions!(
    lustrine,
    [
        NewProject,
        OpenProject,
        ImportLatexProject,
        SaveProject,
        SaveProjectAs,
        ExportLatex,
        ExportPdf,
        CloseWindow,
        Quit
    ]
);

struct WorkspaceWindow(AnyWindowHandle, WeakEntity<Workspace>);

impl Global for WorkspaceWindow {}

fn with_workspace(
    cx: &mut App,
    f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>),
) -> bool {
    let Some(WorkspaceWindow(window, view)) = cx.try_global::<WorkspaceWindow>() else {
        return false;
    };
    let (window, view) = (*window, view.clone());
    window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| f(view, window, cx))
        })
        .is_ok_and(|result| result.is_ok())
}

fn on_workspace_action<A: Action>(
    cx: &mut App,
    command: fn(&mut Workspace, &mut Window, &mut Context<Workspace>),
) {
    cx.on_action(move |_: &A, cx| {
        // GPUI takes the active window out of its registry during dispatch.
        // Wait until it is back before looking it up to open a dialog or close it.
        cx.defer(move |cx| {
            with_workspace(cx, command);
        });
    });
}

fn configure_menus(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| {
        cx.defer(|cx| {
            if !with_workspace(cx, Workspace::close_project_window) {
                cx.quit();
            }
        });
    });
    on_workspace_action::<CloseWindow>(cx, Workspace::close_project_window);
    on_workspace_action::<NewProject>(cx, Workspace::new_project);
    on_workspace_action::<OpenProject>(cx, Workspace::open_project);
    on_workspace_action::<ImportLatexProject>(cx, Workspace::import_latex_project);
    on_workspace_action::<SaveProject>(cx, |view, window, cx| {
        view.save_document(false, window, cx)
    });
    on_workspace_action::<SaveProjectAs>(cx, |view, window, cx| {
        view.save_document(true, window, cx)
    });
    on_workspace_action::<ExportLatex>(cx, |view, window, cx| {
        view.export_document(false, window, cx)
    });
    on_workspace_action::<ExportPdf>(cx, |view, window, cx| {
        view.export_document(true, window, cx)
    });
    let [quit, close, new, open, save, save_as] = if cfg!(target_os = "macos") {
        ["cmd-q", "cmd-w", "cmd-n", "cmd-o", "cmd-s", "cmd-shift-s"]
    } else {
        [
            "ctrl-q",
            "ctrl-w",
            "ctrl-n",
            "ctrl-o",
            "ctrl-s",
            "ctrl-shift-s",
        ]
    };

    cx.bind_keys([
        KeyBinding::new(quit, Quit, None),
        KeyBinding::new(close, CloseWindow, None),
        KeyBinding::new(new, NewProject, None),
        KeyBinding::new(open, OpenProject, None),
        KeyBinding::new(save, SaveProject, None),
        KeyBinding::new(save_as, SaveProjectAs, None),
    ]);
    cx.set_menus([
        Menu::new("Lustrine").items([MenuItem::action("Quit Lustrine", Quit)]),
        Menu::new("Edit").items([
            MenuItem::action("Undo", gpui_kit::base::input::Undo),
            MenuItem::action("Redo", gpui_kit::base::input::Redo),
            MenuItem::separator(),
            MenuItem::action("Cut", gpui_kit::base::input::Cut),
            MenuItem::action("Copy", gpui_kit::base::input::Copy),
            MenuItem::action("Paste", gpui_kit::base::input::Paste),
            MenuItem::action("Select All", gpui_kit::base::input::SelectAll),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Project", NewProject),
            MenuItem::action("Open Project…", OpenProject),
            MenuItem::action("Import LaTeX Project…", ImportLatexProject),
            MenuItem::action("Save", SaveProject),
            MenuItem::action("Save As…", SaveProjectAs),
            MenuItem::separator(),
            MenuItem::action("Export LaTeX…", ExportLatex),
            MenuItem::action("Export PDF…", ExportPdf),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
    ]);
}

fn sync_theme(window: &mut Window, cx: &mut App) {
    Theme::sync_system_appearance(Some(window), cx);
    apply_workspace_palette(cx);
}

fn apply_workspace_palette(cx: &mut App) {
    Theme::update(cx, |theme| {
        let dark = theme.is_dark();
        let color = |light, night| -> Hsla { rgb(if dark { night } else { light }).into() };
        let surface = color(0xffffff, 0x19191d);
        let inset = color(0xf6f6f8, 0x141417);
        let border = color(0xe4e4e9, 0x2d2d34);
        let hover = color(0xf0f0f3, 0x25252b);
        let selected = color(0xe9e9e9, 0x303030);
        let text = color(0x1b1b20, 0xf0eff3);

        theme.background = surface;
        theme.foreground = text;
        theme.popover = color(0xffffff, 0x1e1e23);
        theme.popover_foreground = text;
        theme.sidebar = inset;
        theme.sidebar_border = border;
        theme.sidebar_foreground = text;
        theme.sidebar_accent = hover;
        theme.sidebar_accent_foreground = text;
        theme.title_bar = inset;
        theme.title_bar_border = border;
        theme.status_bar = inset;
        theme.status_bar_border = border;
        theme.border = border;
        theme.input = color(0xdcdce2, 0x3e3e47);
        theme.muted = hover;
        theme.muted_foreground = color(0x62626e, 0xa2a2af);
        theme.accent = hover;
        theme.accent_foreground = text;
        theme.colors.list = surface;
        theme.list_hover = hover;
        theme.list_active = selected;
        theme.button = surface;
        theme.button_foreground = text;
        theme.button_hover = hover;
        theme.button_active = selected;
        theme.secondary = hover;
        theme.secondary_foreground = text;
        theme.secondary_hover = selected;
        theme.secondary_active = color(0xe1e1e8, 0x3a3a44);
        theme.button_secondary = theme.secondary;
        theme.button_secondary_foreground = theme.secondary_foreground;
        theme.button_secondary_hover = theme.secondary_hover;
        theme.button_secondary_active = theme.secondary_active;
        theme.primary = text;
        theme.primary_foreground = surface;
        theme.primary_hover = color(0x34343d, 0xdcdbe3);
        theme.primary_active = color(0x41414c, 0xcac8d4);
        theme.button_primary = theme.primary;
        theme.button_primary_foreground = theme.primary_foreground;
        theme.button_primary_hover = theme.primary_hover;
        theme.button_primary_active = theme.primary_active;
        theme.ring = color(0x6658bb, 0xa99aef);
        theme.radius = px(6.);
        theme.radius_lg = px(10.);
    });
}

fn main() {
    gpui_kit::application().with_assets(Assets).run(|cx| {
        #[cfg(target_os = "macos")]
        dock_icon::set_unbundled_icon();

        gpui_kit::init(cx);
        Workspace::bind_section_history_keys(cx);

        cx.set_quit_mode(QuitMode::LastWindowClosed);
        configure_menus(cx);

        let mut options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1280.), px(800.)),
                cx,
            ))),
            window_min_size: Some(size(px(860.), px(540.))),
            ..TitleBar::window_options()
        };
        if let Some(titlebar) = &mut options.titlebar {
            titlebar.title = Some("Lustrine".into());
        }

        match gpui_kit::open_window(options, cx, |window, cx| {
            sync_theme(window, cx);
            window.observe_window_appearance(sync_theme).detach();
            let workspace = cx.new(|cx| Workspace::new(window, cx));
            let view = workspace.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                view.update(cx, |view, cx| view.close_project_window(window, cx))
                    .is_err()
            });
            workspace
        }) {
            Ok((window, view)) => {
                cx.set_global(WorkspaceWindow(window, view.downgrade()));
                cx.activate(true);
            }
            Err(error) => {
                eprintln!("Lustrine could not open its main window: {error:#}");
                cx.quit();
            }
        }
    });
}
