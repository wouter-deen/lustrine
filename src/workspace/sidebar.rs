use gpui_kit::{
    App, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Styled as _,
    assets::IconName,
    component::{
        ActiveTheme as _, Placement, Selectable as _,
        button::{Button, ButtonVariants as _},
        label::Label,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

use super::Workspace;

pub(super) const RAIL_WIDTH: Pixels = px(48.);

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
        IconName::FileText,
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
        IconName::Inbox,
    ),
];

fn outline_header(cx: &App) -> Div {
    div()
        .debug_selector(|| "outline-header".into())
        .h_10()
        .flex_shrink_0()
        .flex()
        .items_center()
        .px_3()
        .border_b_1()
        .border_color(cx.theme().sidebar_border)
        .child(
            Label::new("Outline")
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD),
        )
}

impl Workspace {
    pub(super) fn sidebar_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let imported = self.history.document().imported_latex().is_some();
        let mut rail = div()
            .debug_selector(|| "sidebar-rail".into())
            .w(RAIL_WIDTH)
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .py_1()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().sidebar_border);
        for (panel, id, label, icon) in RAIL_BUTTONS {
            if panel == SidebarPanel::Settings {
                rail = rail.child(div().w_5().h(px(1.)).my_1().bg(cx.theme().sidebar_border));
                if imported {
                    continue;
                }
            }
            let selected = self.sidebar_open && self.sidebar_panel == panel;
            rail = rail.child(
                Button::new(id)
                    .debug_selector(move || id.into())
                    .ghost()
                    .rounded(px(7.))
                    .icon(icon)
                    .accessibility_label(label)
                    .tooltip(label)
                    .tooltip_placement(Placement::Right)
                    .selected(selected)
                    .text_color(if selected {
                        cx.theme().foreground
                    } else {
                        cx.theme().muted_foreground
                    })
                    .when(selected, |button| button.bg(cx.theme().list_active))
                    .toggled(selected)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.sidebar_open = !view.sidebar_open || view.sidebar_panel != panel;
                        view.sidebar_panel = panel;
                        if view.sidebar_open
                            && matches!(panel, SidebarPanel::Settings | SidebarPanel::PackageStore)
                        {
                            view.ensure_package_scan(cx);
                        }
                        if view.sidebar_open && panel == SidebarPanel::References {
                            view.sync_references();
                            view.focus_reference_link(window, cx);
                        }
                        cx.notify();
                    })),
            );
        }
        rail
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.projects.edits_blocked();
        let pane = div()
            .debug_selector(|| "sidebar-pane".into())
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().sidebar);
        match self.sidebar_panel {
            SidebarPanel::Outline => {
                let document = self.history.document();
                let pane = pane.child(outline_header(cx));
                if document
                    .imported_latex()
                    .is_some_and(|bundle| bundle.footer().is_none())
                {
                    const IMPORT_GUIDANCE: &str = "Edit the entry file directly. Manage bundled files in Assets and BibTeX in References. Set layout and packages in the LaTeX source.";
                    pane.child(
                        div()
                            .p_3()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                Label::new("Imported LaTeX project")
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM),
                            )
                            .child(
                                Label::new(IMPORT_GUIDANCE)
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground),
                            ),
                    )
                } else {
                    pane.child(
                        self.sections
                            .render(document, self.selected_section(), busy, cx),
                    )
                }
            }
            SidebarPanel::Settings => pane.child(self.document_settings(cx)),
            SidebarPanel::PackageStore => pane.child(self.package_store(cx)),
            SidebarPanel::References => pane.child(self.reference_manager(cx)),
            SidebarPanel::Assets => pane.child(self.assets_panel(cx)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{AssetSource as _, SvgRenderer};
    use gpui_kit::assets::Assets;

    use super::RAIL_BUTTONS;

    #[test]
    fn sidebar_icons_render_from_default_assets() {
        let renderer = SvgRenderer::new(Arc::new(Assets));
        for (_, _, _, icon) in RAIL_BUTTONS {
            let path = icon.path();
            let svg = Assets.load(&path).unwrap().unwrap();
            let image = renderer.render_single_frame(&svg, 1.).unwrap();
            let (pixels, _) = image.as_bytes(0).unwrap().as_chunks::<4>();
            assert!(
                pixels.iter().any(|pixel| pixel[3] != 0),
                "{path} rendered blank"
            );
        }
    }
}
