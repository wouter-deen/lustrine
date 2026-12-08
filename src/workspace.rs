use gpui_kit::{
    AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Styled as _, Window,
    assets::IconName,
    component::{
        Icon, Sizable as _, TitleBar,
        button::{Button, ButtonVariants as _},
        input::{Textarea, TextareaState},
        resizable::{h_resizable, resizable_panel},
        toolbar::Toolbar,
    },
    div,
    prelude::FluentBuilder as _,
    px, rgb,
};

use crate::theme::{
    ACCENT, BACKGROUND, BORDER, ELEVATED, MUTED_TEXT, SECONDARY_TEXT, SURFACE, TEXT,
};

const SIDEBAR_WIDTH: Pixels = px(184.);
const MIN_EDITOR_WIDTH: Pixels = px(340.);
const MIN_PREVIEW_WIDTH: Pixels = px(260.);
const DRAFT_TITLE: &str = "Untitled draft";

pub(crate) struct Workspace {
    draft: Entity<TextareaState>,
    sidebar_open: bool,
}

impl Workspace {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = cx.new(|cx| TextareaState::new(window, cx).placeholder("Start writing…"));
        Self {
            draft,
            sidebar_open: true,
        }
    }

    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (icon, label) = if self.sidebar_open {
            (IconName::PanelLeftClose, "Hide sidebar")
        } else {
            (IconName::PanelLeftOpen, "Show sidebar")
        };

        TitleBar::new()
            .bg(rgb(BACKGROUND))
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .pr_2()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Lustrine"),
                    )
                    .child(
                        div().debug_selector(|| "sidebar-toggle".into()).child(
                            Button::new("toggle-sidebar")
                                .ghost()
                                .xsmall()
                                .icon(icon)
                                .label(label)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sidebar_open = !this.sidebar_open;
                                    cx.notify();
                                })),
                        ),
                    ),
            )
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(SIDEBAR_WIDTH)
            .border_r_1()
            .border_color(rgb(BORDER))
            .bg(rgb(SURFACE))
            .p_3()
            .gap_2()
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED_TEXT))
                    .child("Documents"),
            )
            .child(
                div().debug_selector(|| "scratch-document".into()).child(
                    Button::new("scratch-document")
                        .ghost()
                        .small()
                        .w_full()
                        .justify_start()
                        .bg(rgb(ELEVATED))
                        .icon(symbol(IconName::FileText, 15., ACCENT))
                        .label(DRAFT_TITLE)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.draft.update(cx, |draft, cx| draft.focus(window, cx));
                        })),
                ),
            )
    }

    fn editor(&self) -> impl IntoElement {
        div()
            .debug_selector(|| "editor-pane".into())
            .overflow_hidden()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(BACKGROUND))
            .child(
                pane_bar("Editor").child(
                    Toolbar::new("formatting").disabled(true).px_0().content(
                        div()
                            .ml_1()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED_TEXT))
                            .child("Formatting unavailable"),
                    ),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px_6()
                    .pt_8()
                    .pb_6()
                    .child(
                        div()
                            .px_2()
                            .text_size(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(DRAFT_TITLE),
                    )
                    .child(
                        Textarea::new(&self.draft)
                            .aria_label("Draft text")
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .bg(rgb(BACKGROUND))
                            .text_size(px(15.)),
                    ),
            )
    }

    fn preview() -> impl IntoElement {
        div()
            .debug_selector(|| "preview-pane".into())
            .overflow_hidden()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .bg(rgb(SURFACE))
            .child(pane_bar("Preview"))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .px_6()
                    .text_center()
                    .child(symbol(IconName::BookOpen, 24., MUTED_TEXT))
                    .child(
                        div()
                            .mt_3()
                            .text_size(px(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .child("No typeset preview yet"),
                    )
                    .child(
                        div()
                            .mt_1()
                            .max_w(px(248.))
                            .text_size(px(13.))
                            .text_color(rgb(SECONDARY_TEXT))
                            .child("Typesetting is not available in this build."),
                    ),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_size(px(13.))
            .child(self.title_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(self.sidebar_open, |row| row.child(self.sidebar(cx)))
                    .child(
                        div().flex_1().min_w_0().min_h_0().child(
                            h_resizable("writing-split")
                                .child(
                                    resizable_panel()
                                        .size(px(520.))
                                        .size_range(MIN_EDITOR_WIDTH..Pixels::MAX)
                                        .child(self.editor()),
                                )
                                .child(
                                    resizable_panel()
                                        .size_range(MIN_PREVIEW_WIDTH..Pixels::MAX)
                                        .child(Self::preview()),
                                ),
                        ),
                    ),
            )
            .child(
                div()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .px_3()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED_TEXT))
                    .child("Scratch draft · Closing the window discards changes")
                    .child("Plain text"),
            )
    }
}

fn pane_bar(label: &'static str) -> gpui_kit::Div {
    div()
        .h(px(40.))
        .flex_shrink_0()
        .flex()
        .justify_between()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(rgb(BORDER))
        .px_4()
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(SECONDARY_TEXT))
                .child(label),
        )
}

fn symbol(icon: IconName, size: f32, color: u32) -> Icon {
    Icon::new(icon).size(px(size)).text_color(rgb(color))
}

#[cfg(all(test, debug_assertions))]
mod tests;
