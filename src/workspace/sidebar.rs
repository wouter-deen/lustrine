use gpui_kit::{
    App, Context, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Styled as _,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Placement, Selectable as _, TitleBar,
        button::{Button, ButtonVariants as _},
        label::Label,
        sidebar::SidebarToggleButton,
    },
    div,
    prelude::FluentBuilder as _,
    px, transparent_black,
};

use super::{Workspace, launcher::project_title, menus, project_menu};

pub(super) const COMPACT_SIDEBAR_WIDTH: Pixels = px(88.);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SidebarPanel {
    Outline,
    Settings,
    PackageStore,
    References,
    Assets,
}

const RAIL_BUTTONS: [(SidebarPanel, &str, &str, IconName); 5] = [
    (
        SidebarPanel::Outline,
        "outline-tab",
        "Document outline",
        IconName::ListTree,
    ),
    (
        SidebarPanel::References,
        "references-tab",
        "Reference manager",
        IconName::BookOpen,
    ),
    (
        SidebarPanel::Assets,
        "assets-tab",
        "Assets",
        IconName::Folder,
    ),
    (
        SidebarPanel::Settings,
        "settings-tab",
        "Document settings",
        IconName::Settings2,
    ),
    (
        SidebarPanel::PackageStore,
        "packages-tab",
        "Package Store",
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

fn sidebar_heading(panel: SidebarPanel, cx: &App) -> Div {
    let title = match panel {
        SidebarPanel::Outline => "Outline",
        SidebarPanel::References => "References",
        SidebarPanel::Assets => "Assets",
        SidebarPanel::Settings => "Document settings",
        SidebarPanel::PackageStore => "Package Store",
    };
    div().flex_shrink_0().px_3().pt_2().pb_1().child(
        Label::new(title)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground),
    )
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
        let busy = self.projects.file_action_pending();
        let workspace = cx.weak_entity();
        let context_workspace = workspace.clone();
        let title_control = menus::menu_button(
            Button::new("project-actions")
                .debug_selector(|| "project-actions".into())
                .ghost()
                .when(compact, |button| button.icon(IconName::Ellipsis))
                .when(!compact, |button| {
                    button
                        .min_w_0()
                        .max_w_full()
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
                .disabled(busy || self.trust_pending),
            move |_, cx| project_menu(&workspace, cx),
        );
        let project_control = menus::context_menu(
            div()
                .id("project-title-context")
                .min_w_0()
                .child(title_control),
            move |_, cx| project_menu(&context_workspace, cx),
        );
        if compact {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(self.sidebar_toggle(cx))
                .child(project_control)
        } else {
            div().min_w_0().px_2().pt_2().child(project_control)
        }
    }

    fn sidebar_navigation(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let imported = self.history.document().imported_latex().is_some();
        let nav = div()
            .debug_selector(|| "sidebar-rail".into())
            .flex()
            .gap_1();
        let nav = if compact {
            nav.flex_col().items_center()
        } else {
            nav.justify_between().px_3()
        };
        nav.children(
            RAIL_BUTTONS
                .into_iter()
                .filter(|(panel, ..)| !imported || *panel != SidebarPanel::Settings)
                .map(|(panel, id, label, icon)| {
                    let selected = self.sidebar_open && self.sidebar_panel == panel;
                    Button::new(id)
                        .debug_selector(move || id.into())
                        .ghost()
                        .rounded(px(7.))
                        .icon(icon)
                        .accessibility_label(label)
                        .tooltip(label)
                        .tooltip_placement(if compact {
                            Placement::Right
                        } else {
                            Placement::Bottom
                        })
                        .text_color(if selected {
                            cx.theme().foreground
                        } else {
                            cx.theme().muted_foreground
                        })
                        .selected(selected)
                        .when(selected, |button| button.bg(cx.theme().list_active))
                        .toggled(selected)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.sidebar_open = !view.sidebar_open || view.sidebar_panel != panel;
                            view.sidebar_panel = panel;
                            if view.sidebar_open
                                && matches!(
                                    panel,
                                    SidebarPanel::Settings | SidebarPanel::PackageStore
                                )
                            {
                                view.ensure_package_scan(cx);
                            }
                            if view.sidebar_open && panel == SidebarPanel::References {
                                view.sync_references();
                                view.focus_reference_link(window, cx);
                            }
                            cx.notify();
                        }))
                }),
        )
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
                .child(div().mt_2().child(self.sidebar_navigation(false, cx)))
                .child(
                    div()
                        .mx_3()
                        .mt_2()
                        .border_t_1()
                        .border_color(cx.theme().sidebar_border),
                )
                .child(sidebar_heading(self.sidebar_panel, cx))
                .child(self.sidebar_panel_body(cx))
        }
    }

    fn sidebar_panel_body(&self, cx: &mut Context<Self>) -> Div {
        let body = div().flex().flex_col().flex_1().min_h_0();
        match self.sidebar_panel {
            SidebarPanel::Outline => {
                let document = self.history.document();
                if document
                    .imported_latex()
                    .is_some_and(|bundle| bundle.footer().is_none())
                {
                    body.child(div().px_3().py_2().flex().flex_col().gap_1()
                        .child(Label::new("Imported LaTeX project").text_sm().font_weight(FontWeight::MEDIUM))
                        .child(Label::new("Edit the entry file directly. Its bundled files are in Assets and its bibliography is in References.")
                            .text_sm().text_color(cx.theme().muted_foreground)))
                } else {
                    body.child(self.sections.render(
                        document,
                        self.selected_section(),
                        self.projects.edits_blocked(),
                        cx,
                    ))
                }
            }
            SidebarPanel::Settings => body.child(self.document_settings(cx)),
            SidebarPanel::PackageStore => body.child(self.package_store(cx)),
            SidebarPanel::References => body.child(self.reference_manager(cx)),
            SidebarPanel::Assets => body.child(self.assets_panel(cx)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::app_assets::AppAssets;
    use gpui::{AssetSource as _, SvgRenderer};

    use super::RAIL_BUTTONS;

    #[test]
    fn sidebar_icons_render_from_application_assets() {
        let renderer = SvgRenderer::new(Arc::new(AppAssets));
        for (_, _, _, icon) in RAIL_BUTTONS {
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
