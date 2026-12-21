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
mod preview_cache;
mod preview_link;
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
    px, rgb, rgba, size, transparent_black,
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
    fn for_window(blur_allowed: bool, active: bool, fullscreen: bool) -> Self {
        Self(blur_allowed && active && !fullscreen)
    }

    fn system(window: &Window) -> Self {
        #[cfg(all(target_os = "macos", not(test)))]
        let blur_allowed = !objc2_app_kit::NSWorkspace::sharedWorkspace()
            .accessibilityDisplayShouldReduceTransparency();
        #[cfg(not(all(target_os = "macos", not(test))))]
        let blur_allowed = false;

        Self::for_window(
            blur_allowed,
            window.is_window_active(),
            window.is_fullscreen() || window.is_simple_fullscreen(),
        )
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

fn sync_sidebar_material(root: &mut Root, window: &mut Window, cx: &mut Context<Root>) {
    let material = SidebarMaterial::system(window);
    if material.0 != sidebar_material_enabled(cx) {
        window.set_background_appearance(material.window_background());
        // Clear Kit's opaque Root fill only while the native material is active.
        root.style().background = material.0.then(|| transparent_black().into());
        cx.set_global(material);
        window.refresh();
    }
}

#[cfg(target_os = "macos")]
mod macos_sidebar {
    use super::{Context, Root, Window, sync_sidebar_material};
    use objc2::{AnyThread, DefinedClass as _, define_class, msg_send, rc::Retained, sel};
    use objc2_app_kit::{
        NSWindowDidEnterFullScreenNotification, NSWindowDidExitFullScreenNotification, NSWorkspace,
        NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
    };
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSObject};
    use tokio::sync::mpsc;

    define_class!(
        // SAFETY: NSObject has no subclassing requirements and the only ivar is thread-safe.
        #[unsafe(super = NSObject)]
        #[thread_kind = AnyThread]
        #[name = "LustrineSidebarMaterialObserver"]
        #[ivars = mpsc::Sender<()>]
        struct MaterialObserver;

        impl MaterialObserver {
            #[unsafe(method(sidebarEnvironmentChanged:))]
            fn environment_changed(&self, _: &NSNotification) {
                // A single queued wakeup lets GPUI read the latest state on its own thread.
                let _ = self.ivars().try_send(());
            }
        }
    );

    pub(super) fn observe(window: &Window, cx: &mut Context<Root>) {
        let (sender, mut changes) = mpsc::channel(1);
        let observer = MaterialObserver::alloc().set_ivars(sender);
        // SAFETY: The object was allocated above with its Rust ivars initialized.
        let observer: Retained<MaterialObserver> = unsafe { msg_send![super(observer), init] };
        let windows = NSNotificationCenter::defaultCenter();
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: The selector takes a notification and the observer stays alive until Root releases it.
        unsafe {
            for name in [
                NSWindowDidEnterFullScreenNotification,
                NSWindowDidExitFullScreenNotification,
            ] {
                windows.addObserver_selector_name_object(
                    &observer,
                    sel!(sidebarEnvironmentChanged:),
                    Some(name),
                    None,
                );
            }
            workspace.addObserver_selector_name_object(
                &observer,
                sel!(sidebarEnvironmentChanged:),
                Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                None,
            );
        }
        cx.on_release(move |_, _| {
            // SAFETY: This is the same observer registered above and it is still retained here.
            unsafe {
                windows.removeObserver(&observer);
                workspace.removeObserver(&observer);
            }
        })
        .detach();
        cx.spawn_in(window, async move |root, cx| {
            while changes.recv().await.is_some() {
                if root.update_in(cx, sync_sidebar_material).is_err() {
                    break;
                }
            }
        })
        .detach();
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
        // Shade the surface in light mode and lift it in dark mode, instead of
        // blending a near-match that disappears over some blurred backdrops.
        let hover_overlay: Hsla = rgba(if dark { 0xffffff16 } else { 0x00000010 }).into();
        let selected: Hsla = rgba(if dark { 0xffffff28 } else { 0x0000001c }).into();
        let text = color(0x202426, 0xfafafa);

        theme.background = surface;
        theme.foreground = text;
        theme.popover = color(0xffffff, 0x18181b);
        theme.popover_foreground = text;
        theme.sidebar = if cfg!(target_os = "macos") {
            color(0xfafbfb, 0x18181b)
        } else {
            inset
        };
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
        // Kit's ghost buttons halve accent opacity for dark hover states.
        theme.accent = hover_overlay.alpha(if dark {
            hover_overlay.a * 2.
        } else {
            hover_overlay.a
        });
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
        theme.secondary_active = selected;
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

            let mut options = WindowOptions {
                window_background: WindowBackgroundAppearance::Opaque,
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
                    cx.observe_window_activation(window, sync_sidebar_material)
                        .detach();
                    cx.observe_window_bounds(window, sync_sidebar_material)
                        .detach();
                    // A native fullscreen transition can finish after the last bounds update.
                    #[cfg(target_os = "macos")]
                    macos_sidebar::observe(window, cx);
                    let mut root = Root::new(workspace, window, cx);
                    sync_sidebar_material(&mut root, window, cx);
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
    let window = cx.add_window(|_, _| gpui::Empty);
    cx.update(|cx| {
        window
            .update(cx, |_, window, cx| {
                assert!(!sidebar_material_enabled(cx));
                assert_eq!(
                    SidebarMaterial::system(window).window_background(),
                    WindowBackgroundAppearance::Opaque,
                );
            })
            .unwrap();
    });
}

#[cfg(test)]
#[test]
fn sidebar_blurs_only_in_an_active_windowed_window_when_allowed() {
    use WindowBackgroundAppearance::{Blurred, Opaque};

    for blur_allowed in [false, true] {
        for active in [false, true] {
            for fullscreen in [false, true] {
                let expected = match (blur_allowed, active, fullscreen) {
                    (true, true, false) => Blurred,
                    _ => Opaque,
                };
                assert_eq!(
                    SidebarMaterial::for_window(blur_allowed, active, fullscreen)
                        .window_background(),
                    expected,
                    "allowed={blur_allowed}, active={active}, fullscreen={fullscreen}"
                );
            }
        }
    }
}
