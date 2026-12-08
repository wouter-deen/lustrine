use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, EntityInputHandler as _, Focusable as _,
    Subscription, Window,
    base::input::{
        BufferPoint, DisplayPoint, InputEditsEvent, InputEvent, Point as TextPoint, RopeExt as _,
        TextDecorationCollection,
    },
    component::input::EditorState,
};
use unicode_segmentation::UnicodeSegmentation as _;

use super::*;

pub(super) struct BlockEditor {
    pub(super) input: Entity<EditorState>,
    marks: TextDecorationCollection,
    model_marks: Vec<crate::document::Mark>,
    native_edit: bool,
    visible_rows: usize,
    _events: [Subscription; 3],
}

impl BlockEditor {
    pub(super) fn new(block: &Block, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let id = block.id;
        let input = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(true)
                .scroll_beyond_last_line(Some(0))
                .folding(false)
                .searchable(false)
                .auto_close(false)
                .smart_indent(false)
                .active_line_only_when_focused(true)
                .placeholder("Start writing…")
                .default_value(block.text.as_str())
        });
        let marks = input.update(cx, |input, cx| {
            input.create_decorations_collection(decorations(block, cx), cx)
        });
        let observed = cx.observe_in(&input, window, move |this, input, window, cx| {
            let Some(slot) = this
                .writing
                .inputs
                .get_mut(&id)
                .filter(|slot| slot.input == input)
            else {
                return;
            };
            let rows = input.read(cx).display_map().display_row_count();
            if slot.visible_rows != rows {
                slot.visible_rows = rows;
                cx.notify();
            }
            if this.writing.active != Some(id) && input.read(cx).focus_handle(cx).is_focused(window)
            {
                this.activate_editor(id, cx);
            }
            if this.writing.active == Some(id)
                && !input.update(cx, |input, cx| {
                    input.marked_text_range(window, cx).is_some()
                })
            {
                let Some(span) = this.block_span(id) else {
                    return;
                };
                let input = input.read(cx);
                if input
                    .text()
                    .bytes()
                    .eq(this.writing.projection.text[span.clone()].bytes())
                {
                    let actual = local_bookmark(input, span.start);
                    if let Some(selected) = &this.writing.extended {
                        let clip = |offset: usize| offset.clamp(span.start, span.end);
                        if actual.range == (clip(selected.range.start)..clip(selected.range.end)) {
                            return;
                        }
                        this.clear_extended(cx);
                    }
                    this.observe_bookmark(actual, cx);
                }
            }
        });
        let changed = cx.subscribe_in(
            &input,
            window,
            move |this, input, event: &InputEditsEvent, window, cx| {
                if this
                    .writing
                    .inputs
                    .get(&id)
                    .is_some_and(|slot| &slot.input == input)
                {
                    this.block_edited(id, input, event, window, cx);
                }
            },
        );
        let focused = cx.subscribe_in(
            &input,
            window,
            move |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Focus)
                    && this
                        .writing
                        .inputs
                        .get(&id)
                        .is_some_and(|slot| &slot.input == input)
                    && this.writing.active != Some(id)
                {
                    this.activate_editor(id, cx);
                }
            },
        );
        Self {
            input,
            marks,
            model_marks: block.marks.clone(),
            native_edit: false,
            visible_rows: 0,
            _events: [observed, changed, focused],
        }
    }
}

fn local_bookmark(input: &EditorState, offset: usize) -> Bookmark {
    let range = input.selected_range();
    Bookmark {
        target: EditTarget::Body,
        range: (offset + range.start)..(offset + range.end),
        reversed: input.is_selection_reversed(),
    }
}

impl Workspace {
    pub(in crate::workspace) fn block_input(&self, index: usize) -> Option<&Entity<EditorState>> {
        let block = self.history.document().blocks.get(index)?;
        Some(&self.writing.inputs.get(&block.id)?.input)
    }

    #[cfg(test)]
    pub(in crate::workspace) fn body_value(&self) -> &str {
        &self.writing.projection.text
    }

    #[cfg(test)]
    pub(in crate::workspace) fn body_selection(&self, cx: &App) -> Range<usize> {
        self.body_bookmark(cx).range
    }

    fn block_span(&self, id: Uuid) -> Option<Range<usize>> {
        let index = self
            .history
            .document()
            .blocks
            .iter()
            .position(|block| block.id == id)?;
        self.writing.projection.ranges.get(index).cloned()
    }

    fn activate_editor(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.clear_extended(cx);
        self.writing.reset_context();
        self.writing.active = Some(id);
        self.observe_bookmark(self.body_bookmark(cx), cx);
        cx.notify();
    }

    fn follow_focused_editor(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self
            .active_editor()
            .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window))
        {
            return;
        }
        if let Some((&id, _)) = self
            .writing
            .inputs
            .iter()
            .find(|(_, slot)| slot.input.read(cx).focus_handle(cx).is_focused(window))
        {
            self.activate_editor(id, cx);
        }
    }

    fn active_editor(&self) -> Option<&Entity<EditorState>> {
        Some(&self.writing.inputs.get(&self.writing.active?)?.input)
    }

    pub(super) fn body_bookmark(&self, cx: &App) -> Bookmark {
        if let Some(extended) = &self.writing.extended {
            return extended.clone();
        }
        if let Some((id, editor)) = self.writing.active.zip(self.active_editor())
            && let Some(span) = self.block_span(id)
        {
            return local_bookmark(editor.read(cx), span.start);
        }
        Bookmark::caret(0)
    }

    pub(in crate::workspace) fn focus_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bookmark = self.body_bookmark(cx);
        self.select_body(bookmark, true, window, cx);
    }

    pub(super) fn clear_extended(&mut self, cx: &mut Context<Self>) {
        if self.writing.extended.take().is_some() {
            for slot in self.writing.inputs.values() {
                slot.input
                    .update(cx, |input, cx| input.set_selection_focus(None, cx));
            }
        }
    }

    pub(super) fn select_body(
        &mut self,
        bookmark: Bookmark,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.writing.projection.text.len();
        let range = bookmark.range.start.min(len)..bookmark.range.end.min(len);
        let point = |offset| {
            self.writing
                .projection
                .point(offset)
                .map(|(index, _)| index)
        };
        let (Some(first), Some(last)) = (point(range.start), point(range.end)) else {
            return;
        };
        let active = if bookmark.reversed { first } else { last };
        let id = self.history.document().blocks[active].id;
        let Some(editor) = self.block_input(active).cloned() else {
            return;
        };
        let focus_handle = editor.read(cx).focus_handle(cx);
        let bookmark = Bookmark { range, ..bookmark };
        self.clear_extended(cx);
        self.writing.active = Some(id);
        if first != last {
            self.writing.extended = Some(bookmark.clone());
        }
        for index in first..=last {
            let Some(editor) = self.block_input(index).cloned() else {
                continue;
            };
            let span = &self.writing.projection.ranges[index];
            let local = |byte: usize| byte.saturating_sub(span.start).min(span.len());
            let selected = local(bookmark.range.start)..local(bookmark.range.end);
            editor.update(cx, |input, cx| {
                input.set_selected_range_with_direction(selected, bookmark.reversed, cx);
                input.set_selection_focus(
                    (first != last && index != active).then(|| focus_handle.clone()),
                    cx,
                );
            });
        }
        if focus {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
            self.writing.scroll.scroll_to_item(active);
        }
        self.observe_bookmark(bookmark, cx);
        cx.notify();
    }

    fn observe_bookmark(&mut self, bookmark: Bookmark, cx: &mut Context<Self>) {
        if self.writing.observed_selection != bookmark {
            if self
                .writing
                .typing
                .as_ref()
                .is_some_and(|(at, _)| bookmark.range != (*at..*at))
            {
                self.writing.typing = None;
            }
            if self
                .writing
                .typed
                .is_some_and(|(at, _)| bookmark.range != (at..at))
            {
                self.writing.typed = None;
            }
            self.writing.observed_selection = bookmark;
            cx.notify();
        }
    }

    pub(super) fn sync_body(
        &mut self,
        selection: Option<Bookmark>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if selection.is_some() {
            self.clear_extended(cx);
        }
        let document = self.history.document();
        self.writing.projection = Projection::new(document);
        let mut previous = std::mem::take(&mut self.writing.inputs);
        for block in &document.blocks {
            let slot = if let Some(mut slot) = previous.remove(&block.id) {
                let text_changed = !slot.input.read(cx).text().bytes().eq(block.text.bytes());
                if text_changed {
                    slot.input.update(cx, |input, cx| {
                        input.set_value(block.text.as_str(), window, cx)
                    });
                }
                if text_changed || slot.native_edit || slot.model_marks != block.marks {
                    slot.marks.set(decorations(block, cx), cx);
                    slot.model_marks.clone_from(&block.marks);
                    slot.native_edit = false;
                }
                slot
            } else {
                BlockEditor::new(block, window, cx)
            };
            self.writing.inputs.insert(block.id, slot);
        }
        if !self
            .writing
            .active
            .is_some_and(|id| self.writing.inputs.contains_key(&id))
        {
            self.writing.active = document.blocks.first().map(|block| block.id);
        }
        if let Some(selection) = selection {
            self.select_body(selection, focus, window, cx);
        }
        cx.notify();
    }

    fn block_edited(
        &mut self,
        id: Uuid,
        input: &Entity<EditorState>,
        event: &InputEditsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(span) = self.block_span(id) else {
            return;
        };
        let Some((first, _)) = event.edits().first() else {
            return;
        };
        if let Some(slot) = self.writing.inputs.get_mut(&id) {
            slot.native_edit = true;
        }
        let (_, new) = event.edits().last().expect("at least one edit");
        let local_after = local_bookmark(input.read(cx), 0);
        let before = self.writing.extended.clone().unwrap_or_else(|| {
            if self.writing.active == Some(id) {
                self.writing.observed_selection.clone()
            } else {
                Bookmark::caret(span.start + first.start_byte)
            }
        });
        if new.len() > MAX_SOURCE_BYTES + MAX_BLOCKS {
            self.reject_body_edit(
                "The edit exceeds the document size limit.",
                before,
                window,
                cx,
            );
            return;
        }
        let old = &self.writing.projection.text[span.clone()];
        let local_before = before
            .range
            .start
            .saturating_sub(span.start)
            .min(span.len())
            ..before.range.end.saturating_sub(span.start).min(span.len());
        let whole_snapshot = first.start_byte == 0
            && first.old_end_byte == span.len()
            && local_before != (0..span.len());
        let (changed, insert) = if event.edits().len() == 1 && !whole_snapshot {
            let changed = first.start_byte..first.old_end_byte;
            let Ok(insert) = new.try_slice(first.start_byte..first.new_end_byte) else {
                self.reject_body_edit(
                    "The edit does not align with the block’s text.",
                    before,
                    window,
                    cx,
                );
                return;
            };
            if old.get(changed.clone()).is_none()
                || !old[..changed.start]
                    .bytes()
                    .chain(insert.bytes())
                    .chain(old[changed.end..].bytes())
                    .eq(new.bytes())
            {
                self.reject_body_edit(
                    "The edit no longer matches the block’s text.",
                    before,
                    window,
                    cx,
                );
                return;
            }
            (changed, insert.to_string())
        } else {
            let snapshot = new.to_string();
            let (changed, insert) =
                localize_snapshot(old, &snapshot, local_before, local_after.range.end);
            (changed, insert.to_owned())
        };
        let range = if self.writing.extended.is_some() {
            before.range.clone()
        } else {
            (span.start + changed.start)..(span.start + changed.end)
        };
        let after = Bookmark::caret(range.start + insert.len());
        let native_after = Bookmark {
            range: (span.start + local_after.range.start)..(span.start + local_after.range.end),
            ..local_after
        };
        self.writing.active = Some(id);
        self.replace_body(
            Replacement {
                range,
                insert: &insert,
                before,
                after,
                native: Some((id, native_after)),
                group: !whole_snapshot,
            },
            window,
            cx,
        );
    }

    pub(super) fn replace_selected_body(
        &mut self,
        insert: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.body_bookmark(cx);
        self.replace_body(
            Replacement {
                range: before.range.clone(),
                insert,
                after: Bookmark::caret(before.range.start + insert.len()),
                before,
                native: None,
                group: false,
            },
            window,
            cx,
        );
    }

    fn replace_body(
        &mut self,
        change: Replacement<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Replacement {
            range,
            insert,
            before,
            mut after,
            native,
            group,
        } = change;
        let typing = self
            .writing
            .typing
            .as_ref()
            .filter(|(at, _)| range.is_empty() && *at == range.start)
            .map(|(_, styles)| styles.clone());
        let character =
            range.is_empty() && insert.chars().count() == 1 && !insert.contains(['\n', '\r']);
        let opens_slash = character
            && insert == "/"
            && self
                .writing
                .projection
                .point(range.start)
                .is_some_and(|(index, offset)| {
                    offset == 0 && {
                        let block = &self.history.document().blocks[index];
                        block.kind == BlockKind::Paragraph && block.text.is_empty()
                    }
                });
        let now = Instant::now();
        let merge = group
            && character
            && !opens_slash
            && self.writing.typed.is_some_and(|(at, time)| {
                at == range.start && now.duration_since(time) < UNDO_GROUP
            });
        let caret = range.start + insert.len();
        let mut candidate = self.history.document().clone();
        if let Err(message) = self.writing.projection.replace(
            &mut candidate,
            range.clone(),
            insert,
            typing.as_deref(),
        ) {
            self.reject_body_edit(message, before, window, cx);
            return;
        }
        if candidate == *self.history.document() {
            if native.is_some() {
                self.sync_body(None, false, window, cx);
            }
            return;
        }
        let next = Projection::new(&candidate);
        let stays_in_editor = self.writing.extended.is_none()
            && native.as_ref().is_some_and(|(id, selection)| {
                next.point(caret)
                    .is_some_and(|(index, _)| candidate.blocks[index].id == *id)
                    && selection.range == after.range
            });
        if self.commit_edit(|document| *document = candidate, before.clone(), merge, cx) {
            if stays_in_editor {
                after = native.expect("same editor").1;
            }
            self.record_after(after.clone());
            self.writing.observed_selection = after.clone();
            self.sync_body(
                (!stays_in_editor).then_some(after),
                !stays_in_editor,
                window,
                cx,
            );
            self.writing.typed = character.then_some((caret, now));
            self.writing.typing = typing.filter(|_| character).map(|styles| (caret, styles));
            if opens_slash {
                self.writing.slash = Some((range.start, 0));
            } else if let Some((start, _)) = self.writing.slash {
                self.writing.slash = Some((start, 0));
                if self.slash_match(cx).is_none() {
                    self.writing.slash = None;
                }
            }
        } else {
            self.writing.reset_context();
            self.sync_body(Some(before), false, window, cx);
        }
    }

    pub(super) fn copy_across_blocks(
        &mut self,
        cut: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(selection) = self.writing.extended.as_ref() else {
            return;
        };
        if let Some(text) = self.writing.projection.text.get(selection.range.clone()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
            if cut && !self.projects.edits_blocked() {
                self.replace_selected_body("", window, cx);
            }
            cx.stop_propagation();
        }
    }

    pub(super) fn delete_at_boundary(
        &mut self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.edits_blocked() {
            return;
        }
        if self.writing.extended.is_some() {
            self.replace_selected_body("", window, cx);
            cx.stop_propagation();
            return;
        }
        self.follow_focused_editor(window, cx);
        let before = self.body_bookmark(cx);
        if !before.range.is_empty() {
            return;
        }
        let caret = before.range.start;
        let Some((index, local)) = self.writing.projection.point(caret) else {
            return;
        };
        let ranges = &self.writing.projection.ranges;
        let range = if backwards && local == 0 && index > 0 {
            caret - 1..caret
        } else if !backwards && local == ranges[index].len() && index + 1 < ranges.len() {
            caret..caret + 1
        } else {
            return;
        };
        self.replace_body(
            Replacement {
                after: Bookmark::caret(range.start),
                range,
                insert: "",
                before,
                native: None,
                group: false,
            },
            window,
            cx,
        );
        cx.stop_propagation();
    }

    pub(super) fn move_between_blocks(
        &mut self,
        forward: bool,
        extend: bool,
        vertical: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow_focused_editor(window, cx);
        let text = &self.writing.projection.text;
        let active = self.body_bookmark(cx);
        let head = active.head();
        let anchor = if active.reversed {
            active.range.end
        } else {
            active.range.start
        };
        let Some((index, offset)) = self.writing.projection.point(head) else {
            return;
        };
        let ranges = &self.writing.projection.ranges;
        let block = &ranges[index];
        let adjacent = if forward {
            ranges.get(index + 1)
        } else {
            index.checked_sub(1).and_then(|index| ranges.get(index))
        };
        let next = if !extend && self.writing.extended.is_some() {
            if forward {
                active.range.end
            } else {
                active.range.start
            }
        } else if !extend && !active.range.is_empty() && !vertical {
            return;
        } else if vertical {
            let Some(editor) = self.block_input(index) else {
                return;
            };
            let state = editor.read(cx);
            let buffer = state.text().offset_to_point(offset);
            let display = state.display_map();
            let current =
                display.buffer_pos_to_display_pos(BufferPoint::new(buffer.row, buffer.column));
            let row = if forward {
                Some(current.row + 1).filter(|row| *row < display.display_row_count())
            } else {
                current.row.checked_sub(1)
            };
            if let Some(row) = row {
                if self.writing.extended.is_none() {
                    return;
                }
                let target = display.display_pos_to_buffer_pos(DisplayPoint::new(row, current.col));
                let offset = state
                    .text()
                    .point_to_offset(TextPoint::new(target.line, target.col))
                    .min(block.len());
                let content = &text[block.clone()];
                let floor = content
                    .grapheme_indices(true)
                    .map(|(at, _)| at)
                    .take_while(|&at| at <= offset)
                    .last()
                    .unwrap_or(0);
                block.start + if offset == block.len() { offset } else { floor }
            } else {
                let Some(adjacent) = adjacent else { return };
                if forward {
                    adjacent.start
                } else {
                    adjacent.end
                }
            }
        } else if forward && offset == block.len() {
            let Some(next) = adjacent else { return };
            next.start
        } else if !forward && offset == 0 {
            let Some(previous) = adjacent else { return };
            previous.end
        } else if self.writing.extended.is_some() {
            // Kit handles graphemes within one editor; do the same when extending a
            // document selection whose anchor is owned by a different editor.
            let content = &text[block.clone()];
            if forward {
                content
                    .grapheme_indices(true)
                    .map(|(at, _)| at)
                    .find(|&at| at > offset)
                    .map_or(block.end, |at| block.start + at)
            } else {
                content
                    .grapheme_indices(true)
                    .map(|(at, _)| at)
                    .take_while(|&at| at < offset)
                    .last()
                    .map_or(block.start, |at| block.start + at)
            }
        } else {
            return;
        };
        self.writing.reset_context();
        let selection = if extend {
            Bookmark {
                range: next.min(anchor)..next.max(anchor),
                reversed: next < anchor,
                target: EditTarget::Body,
            }
        } else {
            Bookmark::caret(next)
        };
        self.select_body(selection, true, window, cx);
        cx.stop_propagation();
    }
}

struct Replacement<'a> {
    range: Range<usize>,
    insert: &'a str,
    before: Bookmark,
    after: Bookmark,
    native: Option<(Uuid, Bookmark)>,
    group: bool,
}
