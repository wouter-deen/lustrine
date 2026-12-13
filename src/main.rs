mod app_assets;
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
    MenuItem, QuitMode, Styled as _, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, actions,
    base::Root,
    component::{Theme, TitleBar},
    px, rgb, size, transparent_black,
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

struct SidebarMaterial(bool);

impl Global for SidebarMaterial {}

impl SidebarMaterial {
    fn system() -> Self {
        #[cfg(all(target_os = "macos", not(test)))]
        let enabled = !objc2_app_kit::NSWorkspace::sharedWorkspace()
            .accessibilityDisplayShouldReduceTransparency();
        #[cfg(not(all(target_os = "macos", not(test))))]
        let enabled = false;
        Self(enabled)
    }

    fn window_background(&self) -> WindowBackgroundAppearance {
        if self.0 {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        }
    }
}

/// Whether the shell can expose the native material instead of painting a solid sidebar.
pub(crate) fn sidebar_material_enabled(cx: &App) -> bool {
    cx.try_global::<SidebarMaterial>()
        .is_some_and(|material| material.0)
}

fn apply_sidebar_root_background(root: &mut Root, cx: &App) {
    // Explicit Root styles win over Kit's opaque plugin background. Clearing the
    // override restores the current Kit theme when native blur is disabled.
    root.style().background = sidebar_material_enabled(cx).then(|| transparent_black().into());
}

fn sync_sidebar_material(root: &mut Root, window: &mut Window, cx: &mut Context<Root>) {
    let material = SidebarMaterial::system();
    if material.0 != sidebar_material_enabled(cx) {
        window.set_background_appearance(material.window_background());
        cx.set_global(material);
        apply_sidebar_root_background(root, cx);
        window.refresh();
    }
}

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
        let surface = color(0xfdfdfd, 0x09090b);
        let inset = color(0xf5f6f6, 0x18181b);
        let border = color(0xe8eaea, 0x27272a);
        let hover = color(0xf0f1f1, 0x27272a);
        let hover_overlay = hover.opacity(0.76);
        let selected = color(0xe7e9e9, 0x3f3f46).opacity(0.78);
        let text = color(0x202426, 0xfafafa);

        theme.background = surface;
        theme.foreground = text;
        theme.popover = color(0xffffff, 0x18181b);
        theme.popover_foreground = text;
        theme.sidebar = inset;
        theme.sidebar_border = border;
        theme.sidebar_foreground = color(0x505658, 0xe4e4e7);
        theme.sidebar_accent = hover_overlay;
        theme.sidebar_accent_foreground = text;
        theme.title_bar = inset;
        theme.title_bar_border = border;
        theme.status_bar = inset;
        theme.status_bar_border = border;
        theme.border = border;
        theme.input = color(0xdfe2e2, 0x3f3f46);
        theme.muted = hover;
        theme.muted_foreground = color(0x696f72, 0xa1a1aa);
        theme.accent = hover_overlay;
        theme.accent_foreground = text;
        theme.colors.list = surface;
        theme.list_hover = hover_overlay;
        theme.list_active = selected;
        theme.button = surface;
        theme.button_foreground = text;
        theme.button_hover = hover_overlay;
        theme.button_active = selected;
        theme.secondary = hover;
        theme.secondary_foreground = text;
        theme.secondary_hover = selected;
        theme.secondary_active = color(0xe7e9e9, 0x3f3f46);
        theme.button_secondary = theme.secondary;
        theme.button_secondary_foreground = theme.secondary_foreground;
        theme.button_secondary_hover = theme.secondary_hover;
        theme.button_secondary_active = theme.secondary_active;
        theme.primary = color(0x1b1e20, 0xfafafa);
        theme.primary_foreground = surface;
        theme.primary_hover = color(0x2d3234, 0xe4e4e7);
        theme.primary_active = color(0x3e4548, 0xd4d4d8);
        theme.button_primary = theme.primary;
        theme.button_primary_foreground = theme.primary_foreground;
        theme.button_primary_hover = theme.primary_hover;
        theme.button_primary_active = theme.primary_active;
        theme.ring = color(0x696f72, 0xa1a1aa);
        // Keep the focused border or inset indicator instead of an outer halo.
        theme.focus_ring = false;
        theme.radius = px(8.);
        theme.radius_lg = px(14.);
    });
}

fn main() {
    gpui_kit::application()
        .with_assets(app_assets::AppAssets)
        .run(|cx| {
            #[cfg(target_os = "macos")]
            dock_icon::set_unbundled_icon();

            gpui_kit::init(cx);
            Workspace::bind_section_history_keys(cx);
            Workspace::bind_native_menus(cx);

            cx.set_quit_mode(QuitMode::LastWindowClosed);
            configure_menus(cx);

            let material = SidebarMaterial::system();
            let mut options = WindowOptions {
                window_background: material.window_background(),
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

            cx.set_global(material);
            let mut workspace_view = None;
            match cx.open_window(options, |window, cx| {
                sync_theme(window, cx);
                let workspace = cx.new(|cx| Workspace::new(window, cx));
                let view = workspace.downgrade();
                workspace_view = Some(view.clone());
                window.on_window_should_close(cx, move |window, cx| {
                    view.update(cx, |view, cx| view.close_project_window(window, cx))
                        .is_err()
                });
                cx.new(|cx| {
                    cx.observe_window_appearance(window, |root, window, cx| {
                        sync_theme(window, cx);
                        sync_sidebar_material(root, window, cx);
                    })
                    .detach();
                    cx.observe_window_activation(window, |root, window, cx| {
                        if window.is_window_active() {
                            sync_sidebar_material(root, window, cx);
                        }
                    })
                    .detach();
                    let mut root = Root::new(workspace, window, cx);
                    apply_sidebar_root_background(&mut root, cx);
                    root
                })
            }) {
                Ok(window) => {
                    cx.set_global(WorkspaceWindow(
                        window.into(),
                        workspace_view.expect("open_window ran its build closure"),
                    ));
                    cx.activate(true);
                }
                Err(error) => {
                    eprintln!("Lustrine could not open its main window: {error:#}");
                    cx.quit();
                }
            }
        });
}

#[cfg(test)]
#[gpui::test]
fn sidebar_material_is_disabled_in_tests(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        assert!(!sidebar_material_enabled(cx));
        let material = SidebarMaterial::system();
        assert_eq!(
            material.window_background(),
            WindowBackgroundAppearance::Opaque
        );
        cx.set_global(material);
        assert!(!sidebar_material_enabled(cx));
    });
}
