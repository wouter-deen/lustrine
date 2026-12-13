use gpui_kit::{
    App, Context, Div, DragMoveEvent, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Styled as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Placement, Selectable as _, Sizable as _,
        TitleBar,
        button::{Button, ButtonVariants as _},
        sidebar::SidebarToggleButton,
    },
    div,
    prelude::FluentBuilder as _,
    px, transparent_black,
};

use super::{
    EditTarget, Workspace, assets::AssetDrag, launcher::project_title, menus, project_menu,
    references::ReferenceDrag,
};

pub(super) const COMPACT_SIDEBAR_WIDTH: Pixels = px(88.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkspacePage {
    Editor,
    References,
    Assets,
    Settings,
    Packages,
}

const DESTINATIONS: [(WorkspacePage, &str, &str, IconName); 5] = [
    (
        WorkspacePage::Editor,
        "editor-tab",
        "Editor",
        IconName::FileText,
    ),
    (
        WorkspacePage::References,
        "references-tab",
        "References",
        IconName::BookOpen,
    ),
    (
        WorkspacePage::Assets,
        "assets-tab",
        "Assets",
        IconName::Folder,
    ),
    (
        WorkspacePage::Settings,
        "settings-tab",
        "Document Settings",
        IconName::Settings2,
    ),
    (
        WorkspacePage::Packages,
        "packages-tab",
        "Packages",
        IconName::Package,
    ),
];

pub(super) fn sidebar_background(cx: &App) -> Hsla {
    let theme = cx.theme();
    if crate::sidebar_material_enabled(cx) {
        theme
            .sidebar
            .opacity(if theme.is_dark() { 0.94 } else { 0.90 })
    } else {
        theme.sidebar
    }
}

impl Workspace {
    fn sidebar_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div().debug_selector(|| "sidebar-toggle".into()).child(
            SidebarToggleButton::new()
                .collapsed(!self.sidebar_open)
                .accessibility_label(if self.sidebar_open {
                    "Hide sidebar"
                } else {
                    "Show sidebar"
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar_open = !this.sidebar_open;
                    cx.notify();
                })),
        )
    }

    fn project_controls(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let title = project_title(
            &self.history.document().title,
            self.projects.path.as_deref(),
        );
        let busy = self.projects.file_action_pending() || self.trust_pending;
        let workspace = cx.weak_entity();
        let context_workspace = workspace.clone();
        let title_control = menus::menu_button(
            Button::new("project-actions")
                .debug_selector(|| "project-actions".into())
                .ghost()
                .when(compact, |button| button.icon(IconName::Ellipsis))
                .when(!compact, |button| {
                    button
                        .w_full()
                        .min_w_0()
                        .h(px(36.))
                        .px_2()
                        .label(title.to_owned())
                        .font_weight(FontWeight::SEMIBOLD)
                        .dropdown_caret(true)
                })
                .accessibility_label(format!("Project actions for {title}"))
                .tooltip(if compact {
                    format!("Project actions for {title}")
                } else {
                    title.to_owned()
                })
                .disabled(busy),
            move |_, cx| project_menu(&workspace, cx),
        );
        let project_control = menus::context_menu(
            div()
                .id("project-title-context")
                .min_w_0()
                .when(!compact, |project| project.flex_1())
                .child(title_control),
            move |_, cx| project_menu(&context_workspace, cx),
        );
        let search = Button::new("search-outline")
            .debug_selector(|| "search-outline".into())
            .ghost()
            .icon(IconName::Search)
            .text_color(cx.theme().muted_foreground)
            .accessibility_label("Find a section")
            .tooltip("Find a section")
            .disabled(busy)
            .on_click(cx.listener(|view, _, window, cx| view.open_outline_search(window, cx)));
        if compact {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(self.sidebar_toggle(cx))
                .child(project_control)
                .child(search)
        } else {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .gap_2()
                .px_3()
                .pt_2()
                .child(project_control)
                .child(search)
        }
    }

    fn navigate_page(&mut self, page: WorkspacePage, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_page == page {
            return;
        }
        self.active_page = page;
        window.blur(cx);
        match page {
            WorkspacePage::Editor => self.focus_editor_target(window, cx),
            WorkspacePage::Packages => self.ensure_package_scan(cx),
            WorkspacePage::References => {
                self.sync_references();
                self.focus_reference_link(window, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn reveal_source_for_drop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.projects.edits_blocked()
            && (self.active_page != WorkspacePage::Editor || self.target != EditTarget::Body)
        {
            self.active_page = WorkspacePage::Editor;
            self.set_target(EditTarget::Body, false, window, cx);
        }
    }

    fn sidebar_navigation(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        div()
            .debug_selector(|| "sidebar-rail".into())
            .flex()
            .flex_col()
            .gap_0p5()
            .flex_shrink_0()
            .when(compact, |nav| nav.items_center())
            .when(!compact, |nav| nav.px_2())
            .children(DESTINATIONS.map(|(page, id, label, icon)| {
                let selected = self.active_page == page;
                let color = if selected {
                    cx.theme().foreground
                } else {
                    cx.theme().sidebar_foreground
                };
                let button =
                    Button::new(id)
                        .debug_selector(move || id.into())
                        .ghost()
                        .rounded(cx.theme().radius)
                        .accessibility_label(label)
                        .when(compact, |button| {
                            button
                                .icon(icon)
                                .tooltip(label)
                                .tooltip_placement(Placement::Right)
                        })
                        .when(!compact, |button| {
                            button.w_full().h(px(34.)).px_3().child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_2()
                                    .text_left()
                                    .child(Icon::new(icon).small().flex_shrink_0())
                                    .child(div().truncate().child(label)),
                            )
                        })
                        .text_color(color)
                        .selected(selected)
                        .toggled(selected)
                        .when(selected, |button| button.bg(cx.theme().list_active))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.navigate_page(page, window, cx)
                        }));
                div()
                    .when(!compact, |row| row.w_full())
                    .when(page == WorkspacePage::Editor, |row| {
                        row.on_drag_move(cx.listener(
                            |view, _: &DragMoveEvent<ReferenceDrag>, window, cx| {
                                view.reveal_source_for_drop(window, cx);
                            },
                        ))
                        .on_drag_move(cx.listener(
                            |view, event: &DragMoveEvent<AssetDrag>, window, cx| {
                                if view.has_asset_drag(event.drag(cx)) {
                                    view.reveal_source_for_drop(window, cx);
                                }
                            },
                        ))
                    })
                    .child(button)
            }))
    }

    pub(super) fn sidebar(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = TitleBar::new().bg(transparent_black()).border_b_0();
        let side = div()
            .debug_selector(move || {
                if compact {
                    "compact-sidebar".into()
                } else {
                    "sidebar-pane".into()
                }
            })
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(sidebar_background(cx));
        if compact {
            side.w(COMPACT_SIDEBAR_WIDTH)
                .child(bar)
                .child(self.project_controls(true, cx))
                .child(
                    div()
                        .mx_5()
                        .my_2()
                        .border_t_1()
                        .border_color(cx.theme().sidebar_border),
                )
                .child(self.sidebar_navigation(true, cx))
        } else {
            side.w_full()
                .child(bar.child(self.sidebar_toggle(cx)))
                .child(self.project_controls(false, cx))
                .child(div().mt_3().child(self.sidebar_navigation(false, cx)))
                .child(self.sidebar_outline(cx))
        }
    }

    fn sidebar_outline(&self, cx: &mut Context<Self>) -> Div {
        let document = self.history.document();
        let outline = div()
            .debug_selector(|| "sidebar-outline".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .mt_5()
            .child(
                div()
                    .flex_shrink_0()
                    .px_4()
                    .pb_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Outline"),
            );
        if let Some(bundle) = document
            .imported_latex()
            .filter(|bundle| bundle.footer().is_none())
        {
            outline.child(
                div().px_2().child(
                    Button::new("imported-source")
                        .ghost()
                        .icon(IconName::FileText)
                        .label(bundle.main().to_owned())
                        .max_w_full()
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.jump_to_section(None, window, cx)
                        })),
                ),
            )
        } else {
            outline.child(self.sections.render(
                document,
                self.selected_section(),
                self.projects.edits_blocked(),
                cx,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DESTINATIONS;
    use crate::app_assets::AppAssets;
    use gpui::{AssetSource as _, SvgRenderer};
    use std::sync::Arc;

    #[test]
    fn sidebar_icons_render_from_application_assets() {
        let renderer = SvgRenderer::new(Arc::new(AppAssets));
        for (_, _, _, icon) in DESTINATIONS {
            let path = icon.path();
            let svg = AppAssets.load(&path).unwrap().unwrap();
            let image = renderer.render_single_frame(&svg, 1.).unwrap();
            let (pixels, _) = image.as_bytes(0).unwrap().as_chunks::<4>();
            assert!(
                pixels.iter().any(|pixel| pixel[3] != 0),
                "{path} rendered blank"
            );
        }
    }
}
