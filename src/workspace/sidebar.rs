use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Styled as _,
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
        SidebarPanel::Settings,
        "settings-tab",
        "Document settings",
        IconName::Settings,
    ),
    (
        SidebarPanel::PackageStore,
        "packages-tab",
        "Package Store",
        IconName::Inbox,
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
];

impl Workspace {
    pub(super) fn sidebar_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let imported = self.history.document().imported_latex().is_some();
        div()
            .debug_selector(|| "sidebar-rail".into())
            .w(RAIL_WIDTH)
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .py_2()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .children(
                RAIL_BUTTONS
                    .into_iter()
                    .filter(|(panel, ..)| !imported || *panel != SidebarPanel::Settings)
                    .map(|(panel, id, label, icon)| {
                        let selected = self.sidebar_open && self.sidebar_panel == panel;
                        Button::new(id)
                            .debug_selector(move || id.into())
                            .ghost()
                            .icon(icon)
                            .accessibility_label(label)
                            .tooltip(label)
                            .tooltip_placement(Placement::Right)
                            .selected(selected)
                            .when(selected, |button| button.bg(cx.theme().list_active))
                            .toggled(selected)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.sidebar_open =
                                    !view.sidebar_open || view.sidebar_panel != panel;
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

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.projects.edits_blocked();
        let pane = div()
            .debug_selector(|| "sidebar-pane".into())
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().sidebar);
        match self.sidebar_panel {
            SidebarPanel::Outline if self.history.document().imported_latex().is_some_and(|bundle| bundle.footer().is_none()) => pane.child(
                div().p_3().flex().flex_col().gap_2()
                    .child(Label::new("Imported LaTeX project"))
                    .child(Label::new("Edit the entry file directly. Manage bundled files in Assets and BibTeX in References. Set layout and packages in the LaTeX source.")),
            ),
            SidebarPanel::Outline => pane.child(self.sections.render(
                self.history.document(),
                self.selected_section(),
                busy,
                cx,
            )),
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
