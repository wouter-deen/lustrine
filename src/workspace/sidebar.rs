use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Styled as _,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Placement, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        label::Label,
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

use super::Workspace;
use crate::document::{FontSize, Settings, Template};

pub(super) const RAIL_WIDTH: Pixels = px(48.);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SidebarPanel {
    Outline,
    Settings,
    PackageStore,
}

const RAIL_BUTTONS: [(SidebarPanel, &str, &str, IconName); 3] = [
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
];

const PAGE_PRESETS: [(Template, &str); 3] = [
    (Template::Letter, "Letter"),
    (Template::Article, "Letter (1 in)"),
    (Template::Compact, "Compact"),
];
const FONT_SIZES: [(FontSize, &str); 3] = [
    (FontSize::Pt10, "10 pt"),
    (FontSize::Pt11, "11 pt"),
    (FontSize::Pt12, "12 pt"),
];

impl Workspace {
    pub(super) fn sidebar_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
            .children(RAIL_BUTTONS.map(|(panel, id, label, icon)| {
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
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.sidebar_open = !view.sidebar_open || view.sidebar_panel != panel;
                        view.sidebar_panel = panel;
                        if view.sidebar_open
                            && matches!(panel, SidebarPanel::Settings | SidebarPanel::PackageStore)
                        {
                            view.ensure_package_scan(cx);
                        }
                        cx.notify();
                    }))
            }))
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
            SidebarPanel::Outline => pane.child(self.sections.render(
                self.history.document(),
                self.selected_section(),
                busy,
                cx,
            )),
            SidebarPanel::Settings => pane.child(
                div()
                    .id("document-settings")
                    .debug_selector(|| "document-settings".into())
                    .size_full()
                    .overflow_y_scrollbar()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .child(Label::new("Document settings"))
                    .child(self.setting_row(
                        "page-preset",
                        "Page preset",
                        PAGE_PRESETS,
                        |s| &mut s.template,
                        cx,
                    ))
                    .child(self.setting_row(
                        "font-size",
                        "Font size",
                        FONT_SIZES,
                        |s| &mut s.font_size,
                        cx,
                    ))
                    .child(self.enabled_package_settings(cx)),
            ),
            SidebarPanel::PackageStore => pane.child(self.package_store(cx)),
        }
    }

    fn setting_row<T: Copy + PartialEq + 'static, const N: usize>(
        &self,
        id: &'static str,
        label: &'static str,
        options: [(T, &'static str); N],
        field: fn(&mut Settings) -> &mut T,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut settings = self.history.document().settings;
        let current = *field(&mut settings);
        let value = options
            .iter()
            .find_map(|&(option, name)| (option == current).then_some(name))
            .expect("settings menu lists all values");
        let weak = cx.entity().downgrade();
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap_1()
            .text_sm()
            .child(Label::new(label))
            .child(
                Button::new(id)
                    .debug_selector(move || id.into())
                    .xsmall()
                    .label(value)
                    .accessibility_label(format!("{label}: {value}"))
                    .dropdown_caret(true)
                    .disabled(self.projects.edits_blocked())
                    .dropdown_menu(move |menu, _, _| {
                        options.into_iter().fold(menu, |menu, (option, name)| {
                            let workspace = weak.clone();
                            menu.item(
                                PopupMenuItem::new(name)
                                    .checked(option == current)
                                    .on_click(move |_, _, cx| {
                                        let _ = workspace.update(cx, |view, cx| {
                                            view.edit(
                                                |document| *field(&mut document.settings) = option,
                                                cx,
                                            );
                                        });
                                    }),
                            )
                        })
                    }),
            )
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
