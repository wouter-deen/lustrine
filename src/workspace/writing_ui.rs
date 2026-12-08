use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, Context, Div, FontStyle, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement,
    KeyBinding, MouseButton, ParentElement as _, ScrollHandle, StatefulInteractiveElement as _,
    Styled as _, Window, actions,
    base::input::{
        AddCursorAbove, AddCursorBelow, Backspace, Copy, Cut, Delete, Enter, Escape, MoveDown,
        MoveLeft, MoveRight, MoveUp, Redo, SelectAll, TextDecoration, Undo,
    },
    component::{
        ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        group_box::{GroupBox, GroupBoxVariants as _},
        input::Textarea,
        label::Label,
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::ScrollableElement as _,
        status_bar::StatusBar,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

use super::{
    EditTarget, Workspace, block_label, document_title, short_label,
    writing::Projection,
    writing_blocks::{BlockCard, block_card},
};
use gpui_kit::base::actions::{SelectDown, SelectLeft, SelectRight, SelectUp};
use uuid::Uuid;

#[path = "writing_editors.rs"]
mod editors;
use crate::document::{Block, BlockKind, Document, MAX_BLOCKS, MAX_SOURCE_BYTES, TextStyle};
use editors::BlockEditor;

const STYLES: [TextStyle; 3] = [TextStyle::Bold, TextStyle::Italic, TextStyle::Code];
const BLOCK_TYPES: [BlockKind; 6] = [
    BlockKind::Paragraph,
    BlockKind::Heading,
    BlockKind::Subheading,
    BlockKind::Subsubheading,
    BlockKind::BulletItem,
    BlockKind::NumberedItem,
];
const UNDO_GROUP: Duration = Duration::from_millis(750);
const BOOKMARK_LIMIT: usize = 64;

actions!(
    writing,
    [Bold, Italic, InlineCode, MoveBlockUp, MoveBlockDown]
);

pub(crate) fn bind_keys(cx: &mut App) {
    let [bold, italic, code] = if cfg!(target_os = "macos") {
        ["cmd-b", "cmd-i", "cmd-shift-c"]
    } else {
        ["ctrl-b", "ctrl-i", "ctrl-shift-c"]
    };
    cx.bind_keys([
        KeyBinding::new(bold, Bold, Some("Writing")),
        KeyBinding::new(italic, Italic, Some("Writing")),
        KeyBinding::new(code, InlineCode, Some("Writing")),
        KeyBinding::new("alt-shift-up", MoveBlockUp, Some("Writing")),
        KeyBinding::new("alt-shift-down", MoveBlockDown, Some("Writing")),
    ]);
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Bookmark {
    target: EditTarget,
    range: Range<usize>,
    reversed: bool,
}

impl Bookmark {
    fn head(&self) -> usize {
        if self.reversed {
            self.range.start
        } else {
            self.range.end
        }
    }

    fn caret(offset: usize) -> Self {
        Self {
            target: EditTarget::Body,
            range: offset..offset,
            reversed: false,
        }
    }
}

struct SelectionStep {
    before: Bookmark,
    after: Bookmark,
}

pub(super) struct WritingState {
    projection: Projection,
    undo: VecDeque<SelectionStep>,
    redo: VecDeque<SelectionStep>,
    // Active only at the caret where the writer explicitly changed typing style.
    typing: Option<(usize, Vec<TextStyle>)>,
    typed: Option<(usize, Instant)>,
    slash: Option<(usize, usize)>,
    observed_selection: Bookmark,
    inputs: HashMap<Uuid, BlockEditor>,
    active: Option<Uuid>,
    extended: Option<Bookmark>,
    scroll: ScrollHandle,
}

impl WritingState {
    pub(super) fn new(
        document: &Document,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        Self {
            projection: Projection::new(document),
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            typing: None,
            typed: None,
            slash: None,
            observed_selection: Bookmark::caret(0),
            inputs: document
                .blocks
                .iter()
                .map(|block| (block.id, BlockEditor::new(block, window, cx)))
                .collect(),
            active: document.blocks.first().map(|block| block.id),
            extended: None,
            scroll: ScrollHandle::new(),
        }
    }

    pub(super) fn reset_context(&mut self) {
        self.typing = None;
        self.typed = None;
        self.slash = None;
    }
}

impl Workspace {
    pub(super) fn bookmark(&self, cx: &App) -> Bookmark {
        if let Some((field, _)) = &self.metadata {
            let input = field.read(cx);
            Bookmark {
                target: self.target,
                range: input.selected_range(),
                reversed: input.is_selection_reversed(),
            }
        } else {
            self.body_bookmark(cx)
        }
    }

    pub(super) fn commit_edit(
        &mut self,
        change: impl FnOnce(&mut Document),
        before: Bookmark,
        merge: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.projects.edits_blocked() {
            return false;
        }
        let result = if merge {
            self.history.edit_grouped(change, true)
        } else {
            self.history.edit(change)
        };
        match result {
            Ok(true) => {
                if !merge || self.writing.undo.is_empty() {
                    if self.writing.undo.len() == BOOKMARK_LIMIT {
                        self.writing.undo.pop_front();
                    }
                    self.writing.undo.push_back(SelectionStep {
                        after: before.clone(),
                        before,
                    });
                }
                self.writing.redo.clear();
                self.writing.typed = None;
                self.document_changed(cx);
                cx.notify();
                true
            }
            Ok(false) => false,
            Err(error) => {
                self.projects.notice = Some(error);
                cx.notify();
                false
            }
        }
    }

    fn reject_body_edit(
        &mut self,
        message: &str,
        before: Bookmark,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.projects.notice = Some(message.into());
        self.writing.reset_context();
        self.sync_body(Some(before), false, window, cx);
    }

    fn record_after(&mut self, after: Bookmark) {
        if let Some(step) = self.writing.undo.back_mut() {
            step.after = after;
        }
    }

    fn finish_body_edit(&mut self, after: Bookmark, window: &mut Window, cx: &mut Context<Self>) {
        self.record_after(after.clone());
        self.sync_body(Some(after), true, window, cx);
    }

    pub(super) fn history_step(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.bookmark(cx);
        if self.projects.edits_blocked()
            || !(if redo {
                self.history.redo()
            } else {
                self.history.undo()
            })
        {
            return;
        }
        let restore = if redo {
            self.writing.redo.pop_back().map(|step| {
                let selection = step.after.clone();
                self.writing.undo.push_back(step);
                selection
            })
        } else {
            self.writing.undo.pop_back().map(|step| {
                let selection = step.before.clone();
                self.writing.redo.push_back(step);
                selection
            })
        }
        .unwrap_or(current);
        self.writing.reset_context();
        self.set_target(restore.target, false, window, cx);
        if restore.target == EditTarget::Body {
            self.sync_body(Some(restore), true, window, cx);
        } else {
            self.sync_body(None, false, window, cx);
            self.metadata
                .as_ref()
                .expect("metadata field")
                .0
                .update(cx, |input, cx| {
                    input.set_selected_range_with_direction(restore.range, restore.reversed, cx);
                    input.focus(window, cx);
                });
        }
        self.document_changed(cx);
    }

    fn style_active(&self, range: Range<usize>, style: TextStyle) -> bool {
        if let Some((_, styles)) = self
            .writing
            .typing
            .as_ref()
            .filter(|(at, _)| range.is_empty() && *at == range.start)
        {
            return styles.contains(&style);
        }
        self.writing
            .projection
            .has_style(self.history.document(), range, style)
    }

    fn format(&mut self, style: TextStyle, window: &mut Window, cx: &mut Context<Self>) {
        if self.target != EditTarget::Body || self.projects.edits_blocked() {
            return;
        }
        let before = self.bookmark(cx);
        self.writing.typed = None;
        self.writing.slash = None;
        if before.range.is_empty() {
            let at = before.range.start;
            if self.current_kind(at).is_some_and(is_tex) {
                return;
            }
            let styles = STYLES
                .into_iter()
                .filter(|&candidate| {
                    self.style_active(before.range.clone(), candidate) ^ (candidate == style)
                })
                .collect();
            self.writing.typing = Some((at, styles));
            self.focus_body(window, cx);
            cx.notify();
        } else {
            self.writing.typing = None;
            let project = Projection::new(self.history.document());
            let range = before.range.clone();
            if self.commit_edit(
                |document| project.toggle(document, range, style),
                before.clone(),
                false,
                cx,
            ) {
                self.finish_body_edit(before, window, cx);
            }
        }
    }

    fn current_kind(&self, offset: usize) -> Option<BlockKind> {
        let (index, _) = self.writing.projection.point(offset)?;
        Some(self.history.document().blocks.get(index)?.kind)
    }

    fn change_kind(
        &mut self,
        kind: BlockKind,
        slash: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.target != EditTarget::Body {
            return;
        }
        let before = self.bookmark(cx);
        let range = slash
            .as_ref()
            .map_or_else(|| before.range.clone(), |range| range.start..range.start);
        let parts = self.writing.projection.selected(range);
        let next = slash
            .as_ref()
            .map_or_else(|| before.clone(), |range| Bookmark::caret(range.start));
        self.writing.reset_context();
        if self.commit_edit(
            |document| {
                if document.blocks.is_empty() {
                    document.blocks.push(Block::new(kind));
                }
                for block in document.blocks.get_mut(parts).into_iter().flatten() {
                    if slash.is_some() {
                        block.text.clear();
                        block.marks.clear();
                    } else if is_tex(block.kind) || is_tex(kind) {
                        continue;
                    }
                    block.kind = kind;
                }
            },
            before,
            false,
            cx,
        ) {
            self.finish_body_edit(next, window, cx);
        }
    }

    pub(super) fn add_block(
        &mut self,
        kind: BlockKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.target != EditTarget::Body {
            return;
        }
        let before = self.bookmark(cx);
        let len = self.history.document().blocks.len();
        let insert = self
            .writing
            .projection
            .point(before.range.end)
            .map_or(len, |(index, _)| index + 1);
        self.writing.reset_context();
        if self.commit_edit(
            |document| document.blocks.insert(insert, Block::new(kind)),
            before,
            false,
            cx,
        ) {
            let offset = Projection::new(self.history.document()).ranges[insert].start;
            self.finish_body_edit(Bookmark::caret(offset), window, cx);
        }
    }

    fn move_blocks(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.target != EditTarget::Body {
            return;
        }
        let before = self.bookmark(cx);
        let ranges = &self.writing.projection.ranges;
        let parts = self.writing.projection.selected(before.range.clone());
        if parts.is_empty() || (down && parts.end >= ranges.len()) || (!down && parts.start == 0) {
            return;
        }
        let distance = ranges[if down { parts.end } else { parts.start - 1 }].len() + 1;
        let mut next = before.clone();
        let offset = |value: usize| {
            if down {
                value + distance
            } else {
                value - distance
            }
        };
        let end = before.range.end.min(ranges[parts.end - 1].end);
        next.range = offset(before.range.start)..offset(end);
        self.writing.reset_context();
        if self.commit_edit(
            |document| {
                if down {
                    document.blocks[parts.start..=parts.end].rotate_right(1);
                } else {
                    document.blocks[parts.start - 1..parts.end].rotate_left(1);
                }
            },
            before,
            false,
            cx,
        ) {
            self.finish_body_edit(next, window, cx);
        }
    }

    fn delete_blocks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.target != EditTarget::Body {
            return;
        }
        let before = self.bookmark(cx);
        let parts = self.writing.projection.selected(before.range.clone());
        if parts.is_empty() {
            return;
        }
        let offset = self.writing.projection.ranges[parts.start].start;
        self.writing.reset_context();
        if self.commit_edit(
            |document| {
                document.blocks.drain(parts);
                if document.blocks.is_empty() {
                    document.blocks.push(Block::new(BlockKind::Paragraph));
                }
            },
            before,
            false,
            cx,
        ) {
            let offset = offset.min(Projection::new(self.history.document()).text.len());
            self.finish_body_edit(Bookmark::caret(offset), window, cx);
        }
    }

    fn slash_match(&self, cx: &App) -> Option<(Range<usize>, Vec<BlockKind>, usize)> {
        let (start, selected) = self.writing.slash?;
        let range = self.body_bookmark(cx).range;
        let (index, _) = self.writing.projection.point(start)?;
        if self.target != EditTarget::Body
            || !range.is_empty()
            || self.writing.projection.ranges[index] != (start..range.start)
        {
            return None;
        }
        let query = self
            .writing
            .projection
            .text
            .get(start..range.start)?
            .strip_prefix('/')?;
        if query.len() > 32 || !query.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ') {
            return None;
        }
        let query = query.to_ascii_lowercase();
        let commands = BLOCK_TYPES
            .into_iter()
            .chain([BlockKind::Equation, BlockKind::RawLatex])
            .filter(|kind| block_label(*kind).to_ascii_lowercase().contains(&query))
            .collect::<Vec<_>>();
        let selected = selected.min(commands.len().saturating_sub(1));
        Some((start..range.start, commands, selected))
    }

    fn move_slash(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        if let Some((range, commands, selected)) = self.slash_match(cx) {
            let next = if down {
                (selected + 1).min(commands.len().saturating_sub(1))
            } else {
                selected.saturating_sub(1)
            };
            self.writing.slash = Some((range.start, next));
            cx.stop_propagation();
            cx.notify();
            return true;
        }
        false
    }

    fn writing_enter(&mut self, action: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.target != EditTarget::Body
            || action.secondary
            || action.shift
            || self.projects.edits_blocked()
        {
            return;
        }
        if let Some((range, commands, selected)) = self.slash_match(cx)
            && let Some(kind) = commands.get(selected)
        {
            self.change_kind(*kind, Some(range), window, cx);
            cx.stop_propagation();
            return;
        }
        if self.writing.extended.is_some() {
            self.replace_selected_body("\n", window, cx);
            cx.stop_propagation();
            return;
        }
        let selection = self.body_bookmark(cx).range;
        if selection.is_empty()
            && let Some((index, _)) = self.writing.projection.point(selection.start)
        {
            let block = &self.history.document().blocks[index];
            if block.text.is_empty()
                && matches!(block.kind, BlockKind::NumberedItem | BlockKind::BulletItem)
            {
                self.change_kind(BlockKind::Paragraph, None, window, cx);
                cx.stop_propagation();
            }
        }
    }

    pub(super) fn writing_surface(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let document = self.history.document();
        let selection = self.body_bookmark(cx).range;
        let kind = self
            .current_kind(self.body_bookmark(cx).head())
            .unwrap_or(BlockKind::Paragraph);
        let busy = self.projects.edits_blocked();
        div()
            .id("writing-surface")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .capture_action(cx.listener(|this, _: &Undo, window, cx| {
                this.history_step(false, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Redo, window, cx| {
                this.history_step(true, window, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .px_4()
                    .pt_3()
                    .pb_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(Label::new(short_label(document_title(document)))),
                    )
                    .child(
                        Button::new("writing-details")
                            .ghost()
                            .xsmall()
                            .label(if self.target == EditTarget::Body {
                                "Details"
                            } else {
                                "Back to writing"
                            })
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                let target = if this.target == EditTarget::Body {
                                    EditTarget::Title
                                } else {
                                    EditTarget::Body
                                };
                                this.set_target(target, true, window, cx);
                            })),
                    ),
            )
            .when(self.target != EditTarget::Body, |pane| {
                pane.child(self.metadata_surface(cx))
            })
            .when(self.target == EditTarget::Body, |pane| {
                pane.child(
                    div()
                        .id("writing-body")
                        .key_context("Writing")
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .on_action(cx.listener(|this, _: &Bold, window, cx| {
                            this.format(TextStyle::Bold, window, cx)
                        }))
                        .on_action(cx.listener(|this, _: &Italic, window, cx| {
                            this.format(TextStyle::Italic, window, cx)
                        }))
                        .on_action(cx.listener(|this, _: &InlineCode, window, cx| {
                            this.format(TextStyle::Code, window, cx)
                        }))
                        .on_action(cx.listener(|this, _: &MoveBlockUp, window, cx| {
                            this.move_blocks(false, window, cx)
                        }))
                        .on_action(cx.listener(|this, _: &MoveBlockDown, window, cx| {
                            this.move_blocks(true, window, cx)
                        }))
                        .capture_action(
                            cx.listener(|_, _: &AddCursorAbove, _, cx| cx.stop_propagation()),
                        )
                        .capture_action(
                            cx.listener(|_, _: &AddCursorBelow, _, cx| cx.stop_propagation()),
                        )
                        .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                            if !this.move_slash(false, cx) {
                                this.move_between_blocks(false, false, true, window, cx);
                            }
                        }))
                        .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                            if !this.move_slash(true, cx) {
                                this.move_between_blocks(true, false, true, window, cx);
                            }
                        }))
                        .capture_action(cx.listener(|this, _: &MoveLeft, window, cx| {
                            this.move_between_blocks(false, false, false, window, cx)
                        }))
                        .capture_action(cx.listener(|this, _: &MoveRight, window, cx| {
                            this.move_between_blocks(true, false, false, window, cx)
                        }))
                        .capture_action(cx.listener(|this, _: &SelectLeft, window, cx| {
                            this.move_between_blocks(false, true, false, window, cx)
                        }))
                        .capture_action(cx.listener(|this, _: &SelectRight, window, cx| {
                            this.move_between_blocks(true, true, false, window, cx)
                        }))
                        .capture_action(cx.listener(|this, _: &SelectUp, window, cx| {
                            this.move_between_blocks(false, true, true, window, cx)
                        }))
                        .capture_action(cx.listener(|this, _: &SelectDown, window, cx| {
                            this.move_between_blocks(true, true, true, window, cx)
                        }))
                        .capture_action(cx.listener(|this, _: &SelectAll, window, cx| {
                            if this.writing.projection.ranges.len() > 1 {
                                this.writing.reset_context();
                                this.select_body(
                                    Bookmark {
                                        target: EditTarget::Body,
                                        range: 0..this.writing.projection.text.len(),
                                        reversed: false,
                                    },
                                    true,
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }
                        }))
                        .capture_action(cx.listener(|this, _: &Copy, window, cx| {
                            this.copy_across_blocks(false, window, cx)
                        }))
                        .capture_action(cx.listener(|this, _: &Cut, window, cx| {
                            this.copy_across_blocks(true, window, cx)
                        }))
                        .capture_action(cx.listener(|this, _: &Backspace, window, cx| {
                            this.delete_at_boundary(true, window, cx)
                        }))
                        .capture_action(cx.listener(|this, _: &Delete, window, cx| {
                            this.delete_at_boundary(false, window, cx)
                        }))
                        .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                            this.writing_enter(action, window, cx)
                        }))
                        .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                            if this.writing.slash.take().is_some() {
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .child(self.format_toolbar(selection, kind, cx))
                        .child(self.editor_cards(cx))
                        .child(StatusBar::new().left(match kind {
                            BlockKind::Equation => {
                                "Display equation · trusted LaTeX math, without delimiters"
                            }
                            BlockKind::RawLatex => "Raw LaTeX · inserted without escaping",
                            _ => "Type / in an empty paragraph for block commands",
                        })),
                )
            })
    }

    fn editor_cards(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let document = self.history.document();
        let busy = self.projects.edits_blocked();
        let mut list_number = 0;
        let view = cx.entity().downgrade();
        div().id("writing-viewport").debug_selector(|| "writing-viewport".into()).relative().flex_1().min_h_0().min_w_0().overflow_hidden()
            .child(div().id("block-editors").debug_selector(|| "block-editor-scroll-area".into()).size_full().overflow_y_scroll().track_scroll(&self.writing.scroll)
                .capture_any_mouse_down(cx.listener(|this, event: &gpui_kit::MouseDownEvent, _, cx| {
                    if event.button == MouseButton::Left {
                        if event.modifiers.alt { cx.stop_propagation(); }
                        else { this.clear_extended(cx); this.writing.reset_context(); cx.notify(); }
                    }
                }))
                .px_4().pt_3()
                .children(document.blocks.iter().enumerate().filter_map(|(index, block)| {
                    list_number = if block.kind == BlockKind::NumberedItem { list_number + 1 } else { 0 };
                    let input = self.block_input(index)?;
                    let view = view.clone();
                    Some(block_card(BlockCard {
                        block, index, input,
                        readonly: busy, list_number,
                        paste_handler: move |clipboard: &gpui_kit::ClipboardItem, window: &mut Window, cx: &mut App| {
                            let Some(text) = clipboard.text() else { return false };
                            view.update(cx, |this, cx| {
                                let notice = if text.len() > MAX_SOURCE_BYTES {
                                    Some("Paste at most 2 MiB of text at a time.")
                                } else if text.split('\n').take(MAX_BLOCKS + 1).count() > MAX_BLOCKS {
                                    Some("Paste at most 4,096 lines at a time.")
                                } else { None };
                                if let Some(notice) = notice {
                                    this.projects.notice = Some(notice.into());
                                    cx.notify();
                                    return true;
                                }
                                if this.writing.extended.is_some() {
                                    this.replace_selected_body(&text, window, cx);
                                    return true;
                                }
                                false
                            }).unwrap_or(false)
                        },
                    }, cx))
                }))
                .when(document.blocks.is_empty(), |pane| pane.child(
                    Button::new("add-first-block").label("Add paragraph").disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.add_block(BlockKind::Paragraph, window, cx)))
                )))
            .vertical_scrollbar(&self.writing.scroll)
            .children(self.slash_menu(cx))
    }

    fn metadata_surface(&self, cx: &mut Context<Self>) -> Div {
        let label = self.target.label();
        div()
            .px_4()
            .pb_3()
            .gap_3()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.document_properties(cx))
            .child(Label::new(label))
            .child(
                Textarea::new(&self.metadata.as_ref().expect("metadata field").0)
                    .aria_label(label)
                    .readonly(self.projects.edits_blocked())
                    .flex_1()
                    .min_h_0()
                    .w_full(),
            )
            .child(Label::new(if self.target == EditTarget::Preamble {
                "Advanced: trusted LaTeX after the generated packages."
            } else {
                "Appears in the document’s title area."
            }))
    }

    fn format_toolbar(
        &self,
        selection: Range<usize>,
        kind: BlockKind,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = self.projects.edits_blocked();
        let weak = cx.entity().downgrade();
        let block_actions = weak.clone();
        let parts = self.writing.projection.selected(selection.clone());
        let can_up = !parts.is_empty() && parts.start > 0;
        let can_down = !parts.is_empty() && parts.end < self.history.document().blocks.len();
        let can_delete = !parts.is_empty();
        div()
            .px_3()
            .py_1()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1()
            .child(
                Button::new("block-type")
                    .ghost()
                    .xsmall()
                    .label(format!("{} ▾", block_label(kind)))
                    .disabled(busy || is_tex(kind))
                    .dropdown_menu(move |mut menu, _, _| {
                        for block in BLOCK_TYPES {
                            let view = weak.clone();
                            menu = menu.item(PopupMenuItem::new(block_label(block)).on_click(
                                move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.change_kind(block, None, window, cx)
                                    });
                                },
                            ));
                        }
                        menu
                    }),
            )
            .children(
                [
                    (TextStyle::Bold, "Bold", "Bold"),
                    (TextStyle::Italic, "Italic", "Italic"),
                    (TextStyle::Code, "Code", "Inline code"),
                ]
                .into_iter()
                .map(|(style, label, name)| {
                    Button::new(("format-mark", style as usize))
                        .ghost()
                        .xsmall()
                        .label(label)
                        .tooltip(name)
                        .accessibility_label(name)
                        .disabled(busy || (selection.is_empty() && is_tex(kind)))
                        .selected(self.style_active(selection.clone(), style))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.format(style, window, cx)),
                        )
                }),
            )
            .child(
                Button::new("organize-blocks")
                    .ghost()
                    .xsmall()
                    .label("Block ▾")
                    .disabled(busy)
                    .dropdown_menu(move |mut menu, _, _| {
                        for (label, operation, enabled) in [
                            ("Insert paragraph after", 0, true),
                            ("Insert equation after", 1, true),
                            ("Insert raw LaTeX after", 2, true),
                            ("Move up", 3, can_up),
                            ("Move down", 4, can_down),
                            ("Remove selected blocks", 5, can_delete),
                        ] {
                            let view = block_actions.clone();
                            menu =
                                menu.item(PopupMenuItem::new(label).disabled(!enabled).on_click(
                                    move |_, window, cx| {
                                        let _ = view.update(cx, |this, cx| match operation {
                                            0 => this.add_block(BlockKind::Paragraph, window, cx),
                                            1 => this.add_block(BlockKind::Equation, window, cx),
                                            2 => this.add_block(BlockKind::RawLatex, window, cx),
                                            3 => this.move_blocks(false, window, cx),
                                            4 => this.move_blocks(true, window, cx),
                                            _ => this.delete_blocks(window, cx),
                                        });
                                    },
                                ));
                        }
                        menu
                    }),
            )
    }

    fn slash_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (range, commands, selected) = self.slash_match(cx)?;
        Some(
            div()
                .id("slash-commands")
                .block_mouse_except_scroll()
                .absolute()
                .top_2()
                .left(px(44.))
                .w(px(208.))
                .child(
                    GroupBox::new()
                        .fill()
                        .title(Label::new("Block commands"))
                        .when(commands.is_empty(), |menu| {
                            menu.child(Label::new("No matching blocks"))
                        })
                        .children(commands.into_iter().enumerate().map(|(index, kind)| {
                            let range = range.clone();
                            Button::new(("slash-command", index))
                                .debug_selector(|| format!("slash-command-{index}"))
                                .xsmall()
                                .ghost()
                                .w_full()
                                .justify_start()
                                .selected(index == selected)
                                .label(block_label(kind))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.change_kind(kind, Some(range.clone()), window, cx);
                                }))
                        })),
                ),
        )
    }

    pub(super) fn jump_to_section(
        &mut self,
        id: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = if let Some(id) = id {
            let Some(index) = self
                .history
                .document()
                .blocks
                .iter()
                .position(|block| block.id == id)
            else {
                return;
            };
            index
        } else {
            0
        };
        let Some(span) = self.writing.projection.ranges.get(index) else {
            return;
        };
        let offset = span.start;
        self.writing.reset_context();
        self.set_target(EditTarget::Body, false, window, cx);
        self.select_body(Bookmark::caret(offset), true, window, cx);
    }

    pub(super) fn add_section_child(
        &mut self,
        parent: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let document = self.history.document();
        let Some((mut index, kind)) = super::sections::child_insertion(document, parent) else {
            return;
        };
        let blank = parent.is_none()
            && document.blocks.len() == 1
            && document.blocks[0].kind == BlockKind::Paragraph
            && document.blocks[0].text.is_empty();
        let section = Block::new(kind);
        let id = if blank {
            index = 0;
            document.blocks[0].id
        } else {
            section.id
        };
        let before = self.bookmark(cx);
        self.writing.reset_context();
        if self.commit_edit(
            |document| {
                if blank {
                    document.blocks[0].kind = kind;
                } else {
                    document.blocks.insert(index, section);
                }
            },
            before,
            false,
            cx,
        ) {
            let offset = Projection::new(self.history.document()).ranges[index].start;
            self.set_target(EditTarget::Body, false, window, cx);
            self.finish_body_edit(Bookmark::caret(offset), window, cx);
            self.sections.reveal(id, cx);
        }
    }
}

fn localize_snapshot<'a>(
    old: &str,
    new: &'a str,
    selection: Range<usize>,
    caret: usize,
) -> (Range<usize>, &'a str) {
    if let Some(prefix) = old.get(..selection.start)
        && let Some(suffix) = old.get(selection.end..)
        && let Some(insert) = new
            .strip_prefix(prefix)
            .and_then(|tail| tail.strip_suffix(suffix))
        && selection.start + insert.len() == caret
    {
        return (selection, insert);
    }

    // Some compositions (e.g. accent dead keys) replace text before the old caret.
    // Prefer the suffix after the actual committed caret to disambiguate repeats.
    let suffix_len = new
        .get(caret..)
        .filter(|suffix| old.ends_with(suffix))
        .map(str::len)
        .unwrap_or_else(|| common_bytes(old.chars().rev(), new.chars().rev()));
    let old_end = old.len() - suffix_len;
    let new_end = new.len() - suffix_len;
    let start = common_bytes(old[..old_end].chars(), new[..new_end].chars());
    (start..old_end, &new[start..new_end])
}

fn common_bytes(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> usize {
    a.zip(b)
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum()
}

fn is_tex(kind: BlockKind) -> bool {
    matches!(kind, BlockKind::Equation | BlockKind::RawLatex)
}

fn decorations(block: &Block, cx: &App) -> Vec<TextDecoration> {
    block
        .marks
        .iter()
        .map(|mark| {
            let style = match mark.style {
                TextStyle::Bold => HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                },
                TextStyle::Italic => HighlightStyle {
                    font_style: Some(FontStyle::Italic),
                    ..Default::default()
                },
                TextStyle::Code => HighlightStyle {
                    background_color: Some(cx.theme().muted),
                    ..Default::default()
                },
            };
            TextDecoration::new(mark.range.clone(), style)
        })
        .collect()
}
