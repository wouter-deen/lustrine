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
    Action, AnyWindowHandle, App, AppContext as _, Bounds, Context, Global, KeyBinding, Menu,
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
    apply_selection_color(cx);
}

fn apply_selection_color(cx: &mut App) {
    Theme::update(cx, |theme| {
        theme.list_active = rgb(if theme.is_dark() { 0x383838 } else { 0xe5e5e5 }).into();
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
