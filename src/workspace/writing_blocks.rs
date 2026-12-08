use gpui_kit::{
    App, ClipboardItem, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Styled as _, Window,
    base::input::RopeExt as _,
    component::{
        ActiveTheme as _, Size,
        input::{Editor, EditorState},
        label::Label,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

use super::block_label;
use crate::document::{Block, BlockKind};

// Kit 0.11's code editor lays out at least two rows even in a shorter frame.
const MIN_VISIBLE_ROWS: usize = 2;
const MAX_VISIBLE_ROWS: usize = 20;

pub(super) struct BlockCard<'a, Paste> {
    pub(super) block: &'a Block,
    pub(super) index: usize,
    pub(super) input: &'a Entity<EditorState>,

    pub(super) readonly: bool,
    pub(super) list_number: usize,
    pub(super) paste_handler: Paste,
}

pub(super) fn block_card<Paste>(card: BlockCard<'_, Paste>, cx: &App) -> impl IntoElement
where
    Paste: Fn(&ClipboardItem, &mut Window, &mut App) -> bool + 'static,
{
    let BlockCard {
        block,
        index,
        input,

        readonly,
        list_number,
        paste_handler,
    } = card;
    let label = block_label(block.kind);
    let state = input.read(cx);
    let display_rows = state.display_map().display_row_count();
    let rows = if display_rows == 0 {
        state.text().lines_len()
    } else {
        display_rows
    }
    .clamp(MIN_VISIBLE_ROWS, MAX_VISIBLE_ROWS);
    // Match Kit's rounded default Editor leading until the first layout publishes it.
    let line_height = state
        .line_height()
        .unwrap_or_else(|| (cx.theme().mono_font_size * 1.5).round());
    // Editor::h sizes the outer Input, including its default padding and 1px border.
    let editor_height = rows * line_height + (Size::default().input_py() + px(1.)) * 2.;
    let marker = match block.kind {
        BlockKind::BulletItem => Some("•".to_owned()),
        BlockKind::NumberedItem => Some(format!("{}.", list_number.max(1))),
        _ => None,
    };

    let editor = Editor::new(input)
        .readonly(readonly)
        .aria_label(label)
        .h(editor_height)
        .on_paste(paste_handler);

    div()
        .id(("writing-block", input.entity_id()))
        .debug_selector(|| format!("writing-block-{index}"))
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .mb_3()
        .gap_2()
        .child(
            div()
                .debug_selector(|| format!("writing-block-label-{index}"))
                .flex()
                .items_center()
                .gap_2()
                .when_some(marker, |header, marker| header.child(Label::new(marker)))
                .child(Label::new(label)),
        )
        .child(
            div()
                .debug_selector(|| format!("writing-block-editor-{index}"))
                .w_full()
                .min_w_0()
                .child(editor),
        )
}

#[cfg(test)]
mod tests {
    use gpui::{
        AppContext as _, Context, Render, ScrollDelta, ScrollEvent, Subscription, TestAppContext,
        VisualTestContext, WindowOptions, point,
    };

    use super::*;

    struct CardFixture {
        block: Block,
        input: Entity<EditorState>,
        _layout_subscription: Subscription,
    }

    impl Render for CardFixture {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().w(px(300.)).child(block_card(
                BlockCard {
                    block: &self.block,
                    index: 0,
                    input: &self.input,

                    readonly: false,
                    list_number: 1,
                    paste_handler: |_: &ClipboardItem, _: &mut Window, _: &mut App| false,
                },
                cx,
            ))
        }
    }

    #[gpui::test]
    fn native_editor_fits_its_wrapped_rows_and_scrolls_past_the_cap(cx: &mut TestAppContext) {
        let (window, fixture) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| {
                    let input = cx.new(|cx| {
                        EditorState::new(window, cx)
                            .line_number(true)
                            .scroll_beyond_last_line(Some(0))
                    });
                    CardFixture {
                        block: Block::new(BlockKind::Paragraph),
                        _layout_subscription: cx.observe(&input, |_, _, cx| cx.notify()),
                        input,
                    }
                })
            })
            .unwrap()
        });
        let mut cx = VisualTestContext::from_window(window, cx);
        let input = cx.update(|_, cx| fixture.read(cx).input.clone());
        let measure = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            let frame = cx.debug_bounds("writing-block-editor-0").unwrap();
            cx.update(|_, cx| {
                let state = input.read(cx);
                let viewport = state.input_bounds();
                let rows = state.display_map().display_row_count();
                let line_height = state.line_height().unwrap();
                assert_eq!(
                    viewport.size.height,
                    rows.clamp(MIN_VISIBLE_ROWS, MAX_VISIBLE_ROWS) * line_height
                );
                assert!(frame.top() < viewport.top());
                assert!(frame.bottom() > viewport.bottom());
                (rows, frame, viewport, state.content_height_f64())
            })
        };
        let (rows, short, viewport, content) = measure(&mut cx);
        assert_eq!(rows, 1);
        assert!(content <= f64::from(f32::from(viewport.size.height)));

        let mut set_text = |text| {
            cx.update(|window, cx| input.update(cx, |state, cx| state.set_value(text, window, cx)));
            measure(&mut cx)
        };
        let (rows, wrapped, _, _) = set_text("wrapped text ".repeat(12));
        assert!((MIN_VISIBLE_ROWS + 1..MAX_VISIBLE_ROWS).contains(&rows));
        assert!(wrapped.size.height > short.size.height);

        let (rows, capped, viewport, content) = set_text("wrapped text ".repeat(160));
        assert!(rows > MAX_VISIBLE_ROWS);
        assert!(capped.size.height > wrapped.size.height);
        assert!(content > f64::from(f32::from(viewport.size.height)));
        cx.simulate_event(ScrollEvent {
            position: viewport.center(),
            delta: ScrollDelta::Lines(point(0., -3.)),
            ..Default::default()
        });
        cx.update(|_, cx| assert!(input.read(cx).scroll_y_f64() < 0.));
        assert_eq!(cx.debug_bounds("writing-block-editor-0"), Some(capped));
    }
}
