use std::path::Path;

use gpui_kit::{
    Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        scroll::ScrollableElement as _,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

use super::Workspace;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Screen {
    Launcher,
    Editing,
    Browsing,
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
        if let Some((field, _)) = &self.metadata {
            field.update(cx, |draft, cx| draft.focus(window, cx));
        } else {
            self.focus_body(window, cx);
        }
        cx.notify();
    }

    pub(super) fn launcher(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.projects.file_action_pending();
        div()
            .debug_selector(|| "project-launcher".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div().px_8().py_10().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(720.))
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_8()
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
                                    .child("Write and typeset LaTeX documents."),
                            ).child(
                                div().flex().flex_wrap().gap_2().mt_3()
                                    .child(
                                        Button::new("launcher-new")
                                            .debug_selector(|| "launcher-new".into())
                                            .primary()
                                            .icon(IconName::Plus)
                                            .label("New project")
                                            .tooltip(if cfg!(target_os = "macos") { "New project (⌘N)" } else { "New project (Ctrl+N)" })
                                            .disabled(busy)
                                            .on_click(cx.listener(|this, _, window, cx| this.new_project(window, cx))),
                                    )
                                    .child(
                                        Button::new("launcher-open")
                                            .debug_selector(|| "launcher-open".into())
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
                                project_list(cx).child(list_row(0, cx).child(
                                    project_row("resume-project", IconName::ArrowRight, title, detail, busy, cx)
                                        .accessibility_label(format!("Resume editing {title}"))
                                        .on_click(cx.listener(|this, _, window, cx| this.resume_project(window, cx))),
                                )),
                            )
                        })
                        .when(!self.projects.recoveries.is_empty(), |content| {
                            content.child(self.launcher_recovery(cx))
                        })
                        .child(self.launcher_recents(cx)),
                ),
            )
    }

    fn launcher_recents(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.projects.file_action_pending();
        let list = project_list(cx);
        let list = if self.projects.recents.is_empty() {
            list.child(
                div()
                    .debug_selector(|| "launcher-empty".into())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .px_5()
                    .py_7()
                    .text_center()
                    .child(icon_tile(IconName::Clock3, cx))
                    .child(
                        div()
                            .mt_1()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(if self.projects.lists_loaded {
                                "No recent projects"
                            } else {
                                "Loading projects…"
                            }),
                    )
                    .when(self.projects.lists_loaded, |empty| {
                        empty.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("Projects you open or save will appear here."),
                        )
                    }),
            )
        } else {
            list.children(
                self.projects
                    .recents
                    .iter()
                    .enumerate()
                    .map(|(index, recent)| {
                        let title = project_title(&recent.title, Some(&recent.path));
                        let path = recent.path.clone();
                        let detail = path.display().to_string();
                        list_row(index, cx).child(
                            project_row(
                                format!("recent-{index}"),
                                IconName::FileText,
                                title,
                                detail,
                                busy,
                                cx,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.open_recent(path.clone(), window, cx);
                                },
                            )),
                        )
                    }),
            )
        };

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(group_heading("Recent projects"))
                    .child(
                        Button::new("launcher-sample")
                            .debug_selector(|| "launcher-sample".into())
                            .small()
                            .ghost()
                            .icon(IconName::BookOpen)
                            .label("Open sample")
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_sample(window, cx)),
                            ),
                    ),
            )
            .child(list)
    }

    fn launcher_recovery(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.projects.file_action_pending();
        div().flex().flex_col().gap_2()
            .child(group_heading("Recovery drafts"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Recover unsaved edits as a separate copy. The original file stays unchanged."))
            .child(project_list(cx).children(self.projects.recoveries.iter().enumerate().map(|(index, draft)| {
                let id = draft.id;
                let title = project_title(&draft.title, draft.path.as_deref());
                let location = draft.path.as_deref().map_or_else(
                    || "Unsaved project".into(),
                    |path| path.display().to_string(),
                );
                let discard_id = format!("discard-{index}");
                list_row(index, cx).child(
                    div().flex().flex_1().min_w_0().items_center().gap_1().pr_2().child(
                        project_row(format!("recover-{index}"), IconName::ArchiveRestore, title, location, busy, cx)
                            .accessibility_label(format!("Open recovery copy of {title}"))
                            .on_click(cx.listener(move |this, _, window, cx| this.recover_document(id, window, cx))),
                    ).child(
                        Button::new(SharedString::from(discard_id.clone()))
                            .debug_selector(move || discard_id.clone())
                            .small()
                            .ghost()
                            .label("Discard…")
                            .accessibility_label(format!("Discard recovery draft of {title}"))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, window, cx| this.discard_recovery(id, window, cx))),
                    ),
                )
            })))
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

fn group_heading(label: &'static str) -> gpui_kit::Div {
    div()
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

fn project_list(cx: &Context<Workspace>) -> gpui_kit::Div {
    div()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
}

fn list_row(index: usize, cx: &Context<Workspace>) -> gpui_kit::Div {
    div().flex().px_1().py_1().when(index > 0, |row| {
        row.border_t_1().border_color(cx.theme().border)
    })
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
        .h(px(54.))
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
                )
                .child(
                    Icon::new(IconName::ChevronRight)
                        .small()
                        .text_color(cx.theme().muted_foreground),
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
