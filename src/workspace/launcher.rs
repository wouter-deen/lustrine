use std::path::{Path, PathBuf};

use gpui_kit::{
    AnyElement, ClipboardItem, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        menu::PopupMenuItem,
        scroll::ScrollableElement as _,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use uuid::Uuid;

use super::{
    Workspace,
    menus::{Menu, context_menu, menu_button},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Screen {
    Launcher,
    Editing,
    Browsing,
}

const HISTORY_PREVIEW_LIMIT: usize = 5;

#[derive(Default)]
pub(super) struct LauncherHistory {
    sections: [HistorySection; 2],
}

#[derive(Clone, Copy, Default)]
struct HistorySection {
    collapsed: bool,
    show_all: bool,
}

#[derive(Clone, Copy)]
enum HistoryGroup {
    Recent,
    Recovery,
}

#[derive(Clone)]
enum LauncherProject {
    Recent { path: PathBuf, is_current: bool },
    Recovery { id: Uuid, original: Option<PathBuf> },
}

impl LauncherProject {
    fn open(&self, workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
        match self {
            Self::Recent { path, .. } => workspace.open_recent(path.clone(), window, cx),
            Self::Recovery { id, .. } => workspace.recover_document(*id, window, cx),
        }
    }

    fn action_label(&self) -> &'static str {
        match self {
            Self::Recent {
                is_current: true, ..
            } => "Resume editing",
            Self::Recent { .. } => "Open project",
            Self::Recovery { .. } => "Recover as a copy",
        }
    }

    fn menu(&self, workspace: &WeakEntity<Workspace>, busy: bool) -> Menu {
        if busy {
            return Menu::new().item(PopupMenuItem::label("File action in progress"));
        }

        let icon = match self {
            Self::Recent {
                is_current: true, ..
            } => IconName::ArrowRight,
            Self::Recent { .. } => IconName::FolderOpen,
            Self::Recovery { .. } => IconName::Undo2,
        };
        let project = self.clone();
        let open_workspace = workspace.clone();
        let mut menu =
            Menu::new().item(PopupMenuItem::new(self.action_label()).icon(icon).on_click(
                move |_, window, cx| {
                    let _ = open_workspace.update(cx, |this, cx| project.open(this, window, cx));
                },
            ));

        let path = match self {
            Self::Recent { path, .. } => Some(path.as_path()),
            Self::Recovery { original, .. } => original.as_deref(),
        };
        // Check for moved or missing files only when opening a menu, not during layout.
        if let Some(path) = path.filter(|path| path.is_file()) {
            let path = path.to_string_lossy().into_owned();
            let copy_workspace = workspace.clone();
            menu = menu.item(
                PopupMenuItem::new("Copy file path")
                    .icon(IconName::Copy)
                    .on_click(move |_, _, cx| {
                        if copy_workspace
                            .upgrade()
                            .is_some_and(|view| !view.read(cx).projects.file_action_pending())
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                        }
                    }),
            );
        }

        if let Self::Recovery { id, .. } = *self {
            let workspace = workspace.clone();
            menu = menu.separator().item(
                PopupMenuItem::new("Discard recovery draft…")
                    .icon(IconName::Delete)
                    .on_click(move |_, window, cx| {
                        let _ =
                            workspace.update(cx, |this, cx| this.discard_recovery(id, window, cx));
                    }),
            );
        }
        menu
    }
}

impl Workspace {
    pub(super) fn browse_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen == Screen::Editing
            && !self.projects.file_action_pending()
            && !self.trust_pending
        {
            window.blur(cx);
            self.screen = Screen::Browsing;
            cx.notify();
        }
    }

    pub(super) fn resume_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen != Screen::Browsing || self.projects.file_action_pending() {
            return;
        }
        self.screen = Screen::Editing;
        if self.active_page == super::WorkspacePage::Editor {
            self.focus_editor_target(window, cx);
        }
        cx.notify();
    }

    pub(super) fn launcher(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.projects.file_action_pending();
        div()
            .debug_selector(|| "project-launcher".into())
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(cx.theme().background.alpha(1.))
            .overflow_y_scrollbar()
            .child(
                div().px_7().py_10().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(680.))
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_6()
                        .child(
                            div().flex().flex_col().gap_2().child(
                                div()
                                    .text_size(px(36.))
                                    .line_height(px(42.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Projects"),
                            ).child(
                                div()
                                    .text_size(px(15.))
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Start a LaTeX project or pick up where you left off."),
                            ).child(
                                div().flex().flex_wrap().gap_2().mt_3()
                                    .child(
                                        Button::new("launcher-new")
                                            .debug_selector(|| "launcher-new".into())
                                            .primary()
                                            .rounded_full()
                                            .icon(IconName::Plus)
                                            .label("New project")
                                            .tooltip(if cfg!(target_os = "macos") { "New project (⌘N)" } else { "New project (Ctrl+N)" })
                                            .disabled(busy)
                                            .on_click(cx.listener(|this, _, window, cx| this.new_project(window, cx))),
                                    )
                                    .child(
                                        Button::new("launcher-open")
                                            .debug_selector(|| "launcher-open".into())
                                            .rounded_full()
                                            .icon(IconName::FolderOpen)
                                            .label("Open project…")
                                            .tooltip(if cfg!(target_os = "macos") { "Open project (⌘O)" } else { "Open project (Ctrl+O)" })
                                            .disabled(busy)
                                            .on_click(cx.listener(|this, _, window, cx| this.open_project(window, cx))),
                                    )
                                    .child(
                                        Button::new("launcher-import")
                                            .debug_selector(|| "launcher-import".into())
                                            .ghost()
                                            .rounded_full()
                                            .icon(IconName::FileInput)
                                            .label("Import LaTeX…")
                                            .tooltip("Import a LaTeX project from a folder or ZIP archive")
                                            .disabled(busy)
                                            .on_click(cx.listener(|this, _, window, cx| this.import_latex_project(window, cx))),
                                    ),
                            ),
                        )
                        .when(self.screen == Screen::Browsing, |content| {
                            let document = self.history.document();
                            let title = project_title(&document.title, self.projects.path.as_deref());
                            let detail = format!("Resume editing · {}", self.projects.status(document));
                            content.child(
                                project_section("Current project").child(
                                    div().rounded_lg().border_1().border_color(cx.theme().border).p_1().flex().child(
                                        project_row("resume-project", IconName::ArrowRight, title, detail, busy, cx)
                                            .accessibility_label(format!("Resume editing {title}"))
                                            .on_click(cx.listener(|this, _, window, cx| this.resume_project(window, cx))),
                                    ),
                                ),
                            )
                        })
                        .child(self.launcher_history_section(HistoryGroup::Recent, cx))
                        .when(!self.projects.recoveries.is_empty(), |content| {
                            content.child(self.launcher_history_section(HistoryGroup::Recovery, cx))
                        })
                        .child(self.launcher_sample(cx)),
                ),
            )
    }

    fn launcher_history_section(&self, group: HistoryGroup, cx: &mut Context<Self>) -> Div {
        let (title, toggle_id, more_id, count) = match group {
            HistoryGroup::Recent => (
                "Recent projects",
                "launcher-recents-toggle",
                "launcher-recents-more",
                self.projects.recents.len(),
            ),
            HistoryGroup::Recovery => (
                "Recovery drafts",
                "launcher-recovery-toggle",
                "launcher-recovery-more",
                self.projects.recoveries.len(),
            ),
        };
        let state = self.launcher_history.sections[group as usize];
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new(toggle_id)
                    .debug_selector(move || toggle_id.into())
                    .ghost()
                    .flex_1()
                    .accessibility_label(format!(
                        "{} {title}",
                        if state.collapsed {
                            "Expand"
                        } else {
                            "Collapse"
                        },
                    ))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        let state = &mut view.launcher_history.sections[group as usize];
                        state.collapsed = !state.collapsed;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .items_center()
                            .gap_2()
                            .text_left()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(
                                Icon::new(if state.collapsed {
                                    IconName::ChevronRight
                                } else {
                                    IconName::ChevronDown
                                })
                                .small(),
                            )
                            .child(title),
                    ),
            )
            .when(
                !state.collapsed && count > HISTORY_PREVIEW_LIMIT,
                |header| {
                    let label = if state.show_all {
                        "Show fewer".into()
                    } else {
                        format!("Show all {count}")
                    };
                    header.child(
                        Button::new(more_id)
                            .debug_selector(move || more_id.into())
                            .ghost()
                            .small()
                            .flex_shrink_0()
                            .accessibility_label(format!("{label}: {title}"))
                            .label(label)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                let state = &mut view.launcher_history.sections[group as usize];
                                state.show_all = !state.show_all;
                                cx.notify();
                            })),
                    )
                },
            );
        project_list()
            .gap_2()
            .child(header)
            .when(!state.collapsed, |section| {
                let limit = if state.show_all {
                    count
                } else {
                    HISTORY_PREVIEW_LIMIT
                };
                section.child(match group {
                    HistoryGroup::Recent => self.launcher_recents(limit, cx),
                    HistoryGroup::Recovery => self.launcher_recovery(limit, cx),
                })
            })
    }

    fn launcher_recents(&self, limit: usize, cx: &mut Context<Self>) -> Div {
        if self.projects.recents.is_empty() {
            div()
                    .debug_selector(|| "launcher-empty".into())
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .px_4()
                    .py_4()
                    .child(icon_tile(IconName::Clock3, cx))
                    .child(
                        div()
                            .min_w_0()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(if self.projects.lists_loaded {
                                "No recent projects yet"
                            } else {
                                "Loading projects…"
                            })
                            .when(self.projects.lists_loaded, |empty| {
                                empty.child(project_hint(
                                    "Create a project, open a Lustrine file, or import a LaTeX folder or ZIP. Projects you open or save appear here.",
                                    cx,
                                ))
                            }),
                    )
        } else {
            project_list().children(self.projects.recents.iter().take(limit).enumerate().map(
                |(index, recent)| {
                    let is_current = self.screen == Screen::Browsing
                        && self.projects.path.as_ref() == Some(&recent.path);
                    self.launcher_list_row(
                        index,
                        project_title(&recent.title, Some(&recent.path)),
                        LauncherProject::Recent {
                            path: recent.path.clone(),
                            is_current,
                        },
                        cx,
                    )
                },
            ))
        }
    }

    fn launcher_recovery(&self, limit: usize, cx: &mut Context<Self>) -> Div {
        project_list()
            .gap_2()
            .child(project_hint(
                "Recover unsaved edits as a separate copy. The original file stays unchanged.",
                cx,
            ))
            .child(
                project_list().children(
                    self.projects.recoveries.iter().take(limit).enumerate().map(
                        |(index, draft)| {
                            self.launcher_list_row(
                                index,
                                project_title(&draft.title, draft.path.as_deref()),
                                LauncherProject::Recovery {
                                    id: draft.id,
                                    original: draft.path.clone(),
                                },
                                cx,
                            )
                        },
                    ),
                ),
            )
    }

    fn launcher_list_row(
        &self,
        index: usize,
        title: &str,
        project: LauncherProject,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.projects.file_action_pending();
        let (row_id, button_id, menu_selector, icon, detail) = match &project {
            LauncherProject::Recent { path, is_current } => {
                let path = path.display();
                (
                    format!("recent-row-{path}"),
                    format!("recent-{index}"),
                    format!("recent-actions-{index}"),
                    IconName::FileText,
                    if *is_current {
                        format!("Currently open · {path}")
                    } else {
                        path.to_string()
                    },
                )
            }
            LauncherProject::Recovery { id, original } => (
                format!("recovery-row-{id}"),
                format!("recover-{index}"),
                // The existing selector now opens the menu containing Discard.
                format!("discard-{index}"),
                IconName::ArchiveRestore,
                original.as_deref().map_or_else(
                    || "Unsaved project".into(),
                    |path| format!("Original: {}", path.display()),
                ),
            ),
        };
        let workspace = cx.weak_entity();
        let open = project.clone();
        let dropdown_project = project.clone();
        let dropdown_workspace = workspace.clone();
        let row = div()
            .id(row_id)
            .flex()
            .items_center()
            .gap_1()
            .py_1()
            .pr_1()
            .when(index > 0, |row| {
                row.border_t_1().border_color(cx.theme().border)
            })
            .child(
                project_row(button_id.clone(), icon, title, detail, busy, cx)
                    .accessibility_label(format!("{}: {title}", project.action_label()))
                    .on_click(cx.listener(move |this, _, window, cx| open.open(this, window, cx))),
            )
            .child(menu_button(
                Button::new(SharedString::from(format!("{button_id}-actions")))
                    .debug_selector(move || menu_selector.clone())
                    .small()
                    .ghost()
                    .icon(IconName::Ellipsis)
                    .rounded(cx.theme().radius_full())
                    .tooltip("More actions")
                    .accessibility_label(format!("More actions for {title}"))
                    .disabled(busy),
                move |_, _| dropdown_project.menu(&dropdown_workspace, busy),
            ));
        context_menu(row, move |_, _| project.menu(&workspace, busy))
    }

    fn launcher_sample(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .pt_4()
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child("New to Lustrine?"),
                    )
                    .child(project_hint(
                        "Explore the editor and document outline with an unsaved example.",
                        cx,
                    )),
            )
            .child(
                Button::new("launcher-sample")
                    .debug_selector(|| "launcher-sample".into())
                    .ghost()
                    .icon(IconName::BookOpen)
                    .label("Open sample")
                    .disabled(self.projects.file_action_pending())
                    .on_click(cx.listener(|this, _, window, cx| this.open_sample(window, cx))),
            )
    }
}

pub(super) fn project_title<'a>(title: &'a str, path: Option<&'a Path>) -> &'a str {
    if title.trim().is_empty() {
        path.and_then(Path::file_stem)
            .and_then(|stem| stem.to_str())
            .unwrap_or("Untitled")
    } else {
        title
    }
}

fn project_section(label: &'static str) -> gpui_kit::Div {
    project_list().gap_2().child(
        div()
            .text_size(px(15.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label),
    )
}

fn project_hint(text: &'static str, cx: &Context<Workspace>) -> gpui_kit::Div {
    div()
        .text_sm()
        .font_weight(FontWeight::NORMAL)
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn project_list() -> gpui_kit::Div {
    div().flex().flex_col()
}

fn project_row(
    id: impl Into<SharedString>,
    icon: IconName,
    title: &str,
    detail: String,
    busy: bool,
    cx: &Context<Workspace>,
) -> Button {
    let id = id.into();
    Button::new(id.clone())
        .debug_selector(move || id.to_string())
        .ghost()
        .flex_1()
        .min_w_0()
        .h(px(44.))
        .disabled(busy)
        .accessibility_label(title.to_owned())
        .tooltip(detail.clone())
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_3()
                .text_left()
                .child(icon_tile(icon, cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_ellipsis()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(title.to_owned()),
                        )
                        .child(
                            div()
                                .text_ellipsis()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(detail),
                        ),
                ),
        )
}

pub(super) fn icon_tile(icon: IconName, cx: &Context<Workspace>) -> gpui_kit::Div {
    div()
        .size(px(34.))
        .flex_shrink_0()
        .rounded_md()
        .flex()
        .items_center()
        .justify_center()
        .bg(cx.theme().muted)
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(icon))
}
