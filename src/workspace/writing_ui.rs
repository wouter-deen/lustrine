use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, AppContext as _, Bounds, Context, DragMoveEvent, Entity, EntityId,
    EntityInputHandler as _, ExternalPaths, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Point, Styled as _, Subscription, Task, Window,
    assets::IconName,
    base::input::{
        Backspace, Copy, Cut, DisplayPoint, Enter, Escape, IndentInline, InputEditsEvent, Paste,
        Redo, RopeExt as _, SelectAll, Undo,
    },
    canvas,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, Size,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputEvent, InputState, Textarea},
        label::Label,
    },
    div, fill,
    prelude::FluentBuilder as _,
    px, relative, rems, size,
};
use uuid::Uuid;

use crate::document::{Block, BlockKind, Document, MAX_SOURCE_BYTES, find_word_caret};

use super::{
    EditTarget, InsertCitation, Workspace, WorkspacePage,
    assets::{AssetDrag, asset_insertion},
    citation_picker::valid_citation_key,
    latex_catalog::{Catalog, InstalledCatalog, project_sources},
    latex_completion::{LatexCompletion, accepted_completion},
    references::{DropCitation, ReferenceDrag},
    sections::{SectionDrop, SectionMove, child_insertion, section_branch, section_parent},
};

const UNDO_GROUP: Duration = Duration::from_millis(750);
const BOOKMARK_LIMIT: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Source,
    Name,
    Details(EditTarget),
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Selection {
    range: Range<usize>,
    reversed: bool,
}

#[derive(Clone)]
pub(super) struct Bookmark {
    section: Option<Uuid>,
    field: Field,
    selection: Selection,
    scroll: Point<Pixels>,
}

struct SelectionStep {
    before: Bookmark,
    after: Bookmark,
}

struct SectionEditors {
    source: Entity<EditorState>,
    name: Entity<InputState>,
    source_text: String,
    name_text: String,
    source_selection: Selection,
    name_selection: Selection,
    completion_backspace: Option<usize>,
    _events: [Subscription; 4],
}

pub(super) struct WritingState {
    section: Option<Uuid>,
    editors: SectionEditors,
    renaming: bool,
    completion: LatexCompletion,
    completion_task: Task<()>,
    positions: HashMap<Option<Uuid>, Bookmark>,
    undo: VecDeque<SelectionStep>,
    redo: VecDeque<SelectionStep>,
    typing: Option<(Field, usize, Instant)>,
    drop_caret: Option<(Point<Pixels>, Bounds<Pixels>)>,
}

impl WritingState {
    pub(super) fn new(
        document: &Document,
        installed: InstalledCatalog,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let completion = LatexCompletion::new(installed);
        Self {
            section: None,
            editors: SectionEditors::new(document, None, &completion, window, cx),
            renaming: false,
            completion,
            completion_task: Task::ready(()),
            positions: HashMap::new(),
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            typing: None,
            drop_caret: None,
        }
    }

    pub(super) fn installed_catalog(&self) -> InstalledCatalog {
        self.completion.installed.clone()
    }

    pub(super) fn refresh_completions(&mut self, cx: &mut Context<Workspace>) {
        self.completion.mark_project_pending();
        let completion = self.completion.clone();
        self.completion_task = cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let Ok(sources) =
                view.read_with(cx, |view, _| project_sources(view.history.document()))
            else {
                return;
            };
            let catalog = cx
                .background_executor()
                .spawn(async move { Catalog::project(sources) })
                .await;
            completion.set_project(catalog);
        });
    }

    pub(super) fn reset_context(&mut self) {
        self.typing = None;
    }
}

impl SectionEditors {
    fn new(
        document: &Document,
        section: Option<Uuid>,
        completion: &LatexCompletion,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let source_text = document.section_source(section).unwrap_or_default();
        let name_text = section_name(document, section);
        let source = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("latex")
                .line_number(true)
                .scroll_beyond_last_line(Some(0))
                .placeholder("Write LaTeX here…")
                .default_value(source_text.as_str());
            let lsp = editor.lsp_mut();
            lsp.completion_provider = Some(Rc::new(completion.clone()));
            lsp.completion_menu.max_width = px(440.);
            editor
        });
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(if section.is_some() {
                    "Untitled section"
                } else {
                    "Untitled document"
                })
                .default_value(name_text.as_str())
        });
        let source_edits = cx.subscribe_in(
            &source,
            window,
            |view, editor, event: &InputEditsEvent, window, cx| {
                if editor == view.source_editor() {
                    view.source_edited(event, window, cx);
                }
            },
        );
        let name_events = cx.subscribe_in(
            &name,
            window,
            |view, input, event: &InputEvent, window, cx| {
                if input != view.section_name_input() || !view.writing.renaming {
                    return;
                }
                let focused = input.focus_handle(cx).is_focused(window);
                match event {
                    InputEvent::Change => {
                        view.name_edited(window, cx);
                    }
                    InputEvent::PressEnter { .. } if focused => {
                        view.finish_section_rename(true, window, cx);
                    }
                    InputEvent::Blur if !focused => {
                        view.finish_section_rename(false, window, cx);
                    }
                    _ => {}
                }
            },
        );
        let source_selection = cx.observe_in(&source, window, |view, editor, window, cx| {
            if &editor != view.source_editor()
                || editor.update(cx, |input, cx| {
                    input.marked_text_range(window, cx).is_some()
                })
            {
                return;
            }
            let editor = editor.read(cx);
            if editor
                .text()
                .bytes()
                .eq(view.writing.editors.source_text.bytes())
            {
                let selection = Selection {
                    range: editor.selected_range(),
                    reversed: editor.is_selection_reversed(),
                };
                if view.writing.editors.source_selection != selection {
                    view.writing.reset_context();
                    view.writing.editors.source_selection = selection;
                }
            }
        });
        let name_selection = cx.observe_in(&name, window, |view, input, window, cx| {
            if &input != view.section_name_input()
                || !view.writing.renaming
                || input.update(cx, |input, cx| {
                    input.marked_text_range(window, cx).is_some()
                })
            {
                return;
            }
            let input = input.read(cx);
            if input
                .text()
                .bytes()
                .eq(view.writing.editors.name_text.bytes())
            {
                let selection = Selection {
                    range: input.selected_range(),
                    reversed: input.is_selection_reversed(),
                };
                if view.writing.editors.name_selection != selection {
                    view.writing.reset_context();
                    view.writing.editors.name_selection = selection;
                }
            }
        });
        Self {
            source,
            name,
            source_text,
            name_text,
            source_selection: Selection::default(),
            name_selection: Selection::default(),
            completion_backspace: None,
            _events: [source_edits, name_events, source_selection, name_selection],
        }
    }
}

fn section_name(document: &Document, section: Option<Uuid>) -> String {
    let name = match section {
        None => document.title.as_str(),
        Some(id) => document
            .blocks
            .iter()
            .find(|block| block.id == id)
            .map_or("", |block| block.text.as_str()),
    };
    // Legacy projects can contain multiline names, but visiting a section does
    // not write back this single-line presentation.
    name.replace(['\n', '\r', '\t'], " ")
}

pub(super) struct SourceDrop {
    editor: EntityId,
    revision: u64,
    before: Bookmark,
    offset: usize,
}

fn source_drop_offset(
    editor: &mut EditorState,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) -> Option<usize> {
    let bounds = editor.text_bounds()?;
    if !editor.input_bounds().contains(&position) {
        return None;
    }
    if editor.text().len() == 0 {
        return Some(0);
    }
    if let Some(index) = editor.character_index_for_point(position, window, cx) {
        let text = editor.text();
        let start = text.offset_utf16_to_offset(index);
        // Kit's platform hit-test finds a character, not the closest caret
        // edge. Resolve the right half of a glyph to the next insertion point.
        if let Some(glyph) = text.slice(start..).chars().next().filter(|ch| *ch != '\n') {
            let end = start + glyph.len_utf8();
            if let (Some(left), Some(right)) = (
                editor.range_to_bounds(&(start..start)),
                editor.range_to_bounds(&(end..end)),
            ) && left.top() == right.top()
                && (position.x - right.left()).abs() < (position.x - left.left()).abs()
            {
                return Some(end);
            }
        }
        return Some(start);
    }

    // Glyph hit-testing misses empty rows and positions past the last glyph. Use
    // the rendered row geometry and Kit's display map to resolve those to row ends.
    if !bounds.contains(&position) {
        return None;
    }
    let map = editor.display_map();
    let first_line = editor.visible_row_range()?.start;
    let first_row = map.buffer_line_to_display_row_range(first_line)?.start;
    let text = editor.text();
    let first_byte = text.line_start_offset(first_line);
    let row_bounds = editor.range_to_bounds(&(first_byte..first_byte))?;
    let row_delta = ((position.y - row_bounds.top()) / row_bounds.size.height).floor() as isize;
    let row = first_row
        .saturating_add_signed(row_delta)
        .min(map.display_row_count().checked_sub(1)?);
    // A column past the row is clamped to its end, including at a soft wrap.
    let end = map.display_pos_to_buffer_pos(DisplayPoint::new(row, text.len()));
    Some(text.line_start_offset(end.line) + end.col)
}

impl Workspace {
    pub(super) fn source_editor(&self) -> &Entity<EditorState> {
        &self.writing.editors.source
    }

    pub(super) fn section_name_input(&self) -> &Entity<InputState> {
        &self.writing.editors.name
    }

    pub(super) fn selected_section(&self) -> Option<Uuid> {
        self.writing.section
    }

    fn can_rename_section(&self, section: Option<Uuid>) -> bool {
        section.is_some() || self.history.document().imported_latex().is_none()
    }

    pub(super) fn rename_section(
        &mut self,
        section: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.edits_blocked() || !self.can_rename_section(section) {
            return;
        }
        self.select_section(section, false, window, cx);
        if self.selected_section() != section {
            return;
        }
        self.active_page = WorkspacePage::Editor;
        self.sections.show(section, cx);
        if !self.writing.renaming {
            self.writing.reset_context();
            let mut bookmark = self.name_bookmark(cx);
            bookmark.selection = Selection {
                range: 0..self.writing.editors.name_text.len(),
                reversed: false,
            };
            self.apply_section_selection(&bookmark, true, window, cx);
        } else {
            self.section_name_input()
                .update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn finish_section_rename(
        &mut self,
        focus_source: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.writing.renaming {
            return false;
        }
        let composing = self.section_name_input().update(cx, |input, cx| {
            input.marked_text_range(window, cx).is_some()
        });
        if composing {
            if focus_source {
                return false;
            }
            // Focus has left the input. Keep the last committed title, not IME preedit.
            let committed = self.writing.editors.name_text.as_str();
            self.section_name_input()
                .update(cx, |input, cx| input.set_value(committed, window, cx));
        } else {
            self.name_edited(window, cx);
        }
        self.writing.renaming = false;
        self.writing.reset_context();
        if focus_source && self.target == EditTarget::Body {
            self.focus_body(window, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn focus_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.source_editor()
            .update(cx, |editor, cx| editor.focus(window, cx));
    }

    pub(super) fn insert_citation(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.target != EditTarget::Body
            || self.projects.edits_blocked()
            || !valid_citation_key(key)
        {
            return;
        }
        let source = self.source_editor().clone();
        let before = self.body_bookmark(cx).selection;
        let replaced = source.update(cx, |editor, cx| {
            if editor.marked_text_range(window, cx).is_some()
                || !editor
                    .text()
                    .bytes()
                    .eq(self.writing.editors.source_text.bytes())
            {
                // Leave IME preedit and queued editor edits to the normal editing path.
                return false;
            }
            // Use the active selection only; a citation is a single insertion.
            editor.set_selected_range_with_direction(before.range.clone(), before.reversed, cx);
            editor.replace(format!(r"\cite{{{key}}}"), window, cx);
            true
        });
        if replaced {
            // The queued InputEditsEvent stores the citation as its own undo step.
            self.writing.editors.source_selection = before;
            self.focus_body(window, cx);
        }
    }

    fn locate_source_drop(
        &mut self,
        editor_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(SourceDrop, Option<Bounds<Pixels>>)> {
        if self.target != EditTarget::Body
            || self.projects.edits_blocked()
            || self.source_editor().entity_id() != editor_id
        {
            return None;
        }
        let before = self.body_bookmark(cx);
        let text = &self.writing.editors.source_text;
        let position = window.mouse_position();
        let (offset, caret) = self.source_editor().update(cx, |editor, cx| {
            if !editor.is_editable()
                || editor.marked_text_range(window, cx).is_some()
                || !editor.text().bytes().eq(text.bytes())
            {
                return None;
            }
            let offset = source_drop_offset(editor, position, window, cx)?;
            Some((offset, editor.range_to_bounds(&(offset..offset))))
        })?;
        text.is_char_boundary(offset).then_some((
            SourceDrop {
                editor: editor_id,
                revision: self.source_revision,
                before,
                offset,
            },
            caret,
        ))
    }

    pub(super) fn source_drop_caret(&self, cx: &App) -> Option<(Point<Pixels>, Bounds<Pixels>)> {
        self.writing.drop_caret.filter(|_| cx.has_active_drag())
    }

    fn show_source_drop(
        &mut self,
        editor: EntityId,
        allowed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let caret = if allowed {
            self.locate_source_drop(editor, window, cx)
                .and_then(|(_, caret)| caret)
                .map(|caret| (window.mouse_position(), caret))
        } else {
            None
        };
        if self.writing.drop_caret != caret {
            self.writing.drop_caret = caret;
            cx.notify();
        }
    }

    fn drop_reference(
        &mut self,
        editor_id: EntityId,
        drag: &ReferenceDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((target, _)) = self.locate_source_drop(editor_id, window, cx) else {
            return;
        };
        let DropCitation {
            key,
            bundle,
            needs_trust,
        } = match self.prepare_reference_drop(drag) {
            Ok(citation) => citation,
            Err(error) => {
                self.projects.notice = Some(error);
                cx.notify();
                return;
            }
        };
        if !valid_citation_key(&key) {
            return;
        }
        let attached = bundle.is_some();
        if self.insert_source_drop(target, &format!(r"\cite{{{key}}}"), bundle, window, cx)
            && attached
        {
            self.refresh_reference_preview(needs_trust, window, cx);
        }
    }

    pub(super) fn insert_source_drop(
        &mut self,
        target: SourceDrop,
        insertion: &str,
        bundle: Option<std::sync::Arc<crate::latex_project::Bundle>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let SourceDrop {
            editor,
            revision,
            before,
            offset,
        } = target;
        let Some(mut text) = self.history.document().section_source(before.section) else {
            return false;
        };
        if self.target != EditTarget::Body
            || self.projects.edits_blocked()
            || self.source_revision != revision
            || self.selected_section() != before.section
            || self.source_editor().entity_id() != editor
            || text != self.writing.editors.source_text
            || !text.is_char_boundary(offset)
            || !self.source_editor().update(cx, |editor, cx| {
                editor.is_editable()
                    && editor.marked_text_range(window, cx).is_none()
                    && editor.text().bytes().eq(text.bytes())
            })
        {
            self.projects.notice =
                Some("The source changed before the drop completed. Try again.".into());
            cx.notify();
            return false;
        }
        if text.len() + insertion.len() > MAX_SOURCE_BYTES {
            self.projects.notice = Some("The section exceeds the 2 MiB document limit.".into());
            cx.notify();
            return false;
        }
        text.insert_str(offset, insertion);
        let section = before.section;
        let caret = offset + insertion.len();
        let after = Bookmark {
            selection: Selection {
                range: caret..caret,
                reversed: false,
            },
            ..before.clone()
        };
        if self.commit_edit(
            |document| {
                if document.replace_section_source(section, text.clone())
                    && let Some(bundle) = bundle
                {
                    document.latex_project = Some(bundle);
                }
            },
            before,
            false,
            cx,
        ) {
            // set_value updates Kit without sending a second edit event to history.
            self.source_editor()
                .update(cx, |editor, cx| editor.set_value(text.as_str(), window, cx));
            self.writing.editors.source_text = text;
            self.apply_section_selection(&after, true, window, cx);
            self.record_after(after);
            return true;
        }
        false
    }

    fn body_bookmark(&self, cx: &App) -> Bookmark {
        let input = self.source_editor().read(cx);
        Bookmark {
            section: self.selected_section(),
            field: Field::Source,
            selection: Selection {
                range: input.selected_range(),
                reversed: input.is_selection_reversed(),
            },
            scroll: input.scroll_offset(),
        }
    }

    fn name_bookmark(&self, cx: &App) -> Bookmark {
        let input = self.section_name_input().read(cx);
        Bookmark {
            section: self.selected_section(),
            field: Field::Name,
            selection: Selection {
                range: input.selected_range(),
                reversed: input.is_selection_reversed(),
            },
            scroll: Point::default(),
        }
    }

    pub(super) fn bookmark(&self, cx: &App) -> Bookmark {
        if let Some((field, _)) = &self.metadata {
            let input = field.read(cx);
            Bookmark {
                section: self.selected_section(),
                field: Field::Details(self.target),
                selection: Selection {
                    range: input.selected_range(),
                    reversed: input.is_selection_reversed(),
                },
                scroll: input.scroll_offset(),
            }
        } else {
            self.body_bookmark(cx)
        }
    }

    fn focused_bookmark(&self, window: &Window, cx: &App) -> Bookmark {
        if self.target == EditTarget::Body
            && self.writing.renaming
            && self
                .section_name_input()
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            self.name_bookmark(cx)
        } else {
            self.bookmark(cx)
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
                self.writing.reset_context();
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

    fn record_after(&mut self, after: Bookmark) {
        if let Some(step) = self.writing.undo.back_mut() {
            step.after = after;
        }
    }

    fn source_edited(
        &mut self,
        event: &InputEditsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backspace = self.writing.editors.completion_backspace.take();
        let Some((edit, snapshot)) = event.edits().last() else {
            return;
        };
        let refresh_completion = backspace == Some(edit.old_end_byte)
            && event.edits().len() == 1
            && edit.start_byte < edit.old_end_byte
            && edit.start_byte == edit.new_end_byte;
        let (completed_snapshot, show_environments) = if event.edits().len() == 1 {
            self.source_editor().update(cx, |editor, cx| {
                let Some(completion) = accepted_completion(
                    &editor.completion_menu_state().items,
                    edit,
                    snapshot,
                    &self.writing.editors.source_text,
                ) else {
                    return (None, false);
                };
                if editor.cursor() != edit.new_end_byte || editor.text() != snapshot {
                    return (None, false);
                }
                // Store both tags together. The queued edit event for the
                // closer then sees the already-stored text and is a no-op.
                let completed_snapshot = completion.closing_edit.map(|edit| {
                    editor.apply_lsp_edits(&vec![edit], window, cx);
                    editor.text().clone()
                });
                editor.set_selected_range(completion.caret..completion.caret, cx);
                (completed_snapshot, completion.show_environments)
            })
        } else {
            (None, false)
        };
        let text = completed_snapshot.as_ref().unwrap_or(snapshot).to_string();
        let typing = event.edits().len() == 1
            && edit.start_byte == edit.old_end_byte
            && text
                .get(edit.start_byte..edit.new_end_byte)
                .is_some_and(|insert| {
                    insert.chars().count() == 1 && !insert.contains(['\n', '\r'])
                });
        if self.store_source(
            text,
            typing.then_some(edit.start_byte..edit.new_end_byte),
            window,
            cx,
        ) && (refresh_completion || show_environments)
        {
            self.source_editor().update(cx, |editor, cx| {
                if (show_environments || editor.cursor() == edit.start_byte)
                    && editor.focus_handle(cx).is_focused(window)
                {
                    editor.show_completions(window, cx);
                }
            });
        }
    }

    fn store_source(
        &mut self,
        text: String,
        typing: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if text == self.writing.editors.source_text {
            return true;
        }
        let section = self.selected_section();
        let mut before = self.body_bookmark(cx);
        before.selection = self.writing.editors.source_selection.clone();
        if text.len() > MAX_SOURCE_BYTES {
            self.projects.notice = Some("The section exceeds the 2 MiB document limit.".into());
            self.restore_editor(before, window, cx);
            return false;
        }
        let now = Instant::now();
        let merge = typing.as_ref().is_some_and(|edit| {
            self.writing.typing.is_some_and(|(field, cursor, time)| {
                field == Field::Source
                    && cursor == edit.start
                    && now.duration_since(time) < UNDO_GROUP
            })
        });
        if self.commit_edit(
            |document| {
                document.replace_section_source(section, text.clone());
            },
            before.clone(),
            merge,
            cx,
        ) {
            self.writing.editors.source_text = text;
            let after = self.body_bookmark(cx);
            self.writing.editors.source_selection = after.selection.clone();
            self.writing.typing = typing.map(|edit| (Field::Source, edit.end, now));
            self.record_after(after);
            true
        } else {
            self.restore_editor(before, window, cx);
            false
        }
    }

    fn name_edited(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let section = self.selected_section();
        if !self.writing.renaming || !self.can_rename_section(section) {
            return true;
        }
        let Some(name) = self.section_name_input().update(cx, |input, cx| {
            if input.marked_text_range(window, cx).is_some() {
                return None;
            }
            Some(input.value().to_string())
        }) else {
            return true;
        };
        if name == self.writing.editors.name_text {
            return true;
        }
        let after = self.name_bookmark(cx);
        let mut before = after.clone();
        before.selection = self.writing.editors.name_selection.clone();
        let previous = &self.writing.editors.name_text;
        let at = before.selection.range.start;
        let end = after.selection.range.start;
        let now = Instant::now();
        let typing = before.selection.range.is_empty()
            && after.selection.range.is_empty()
            && name
                .get(at..end)
                .is_some_and(|insert| insert.chars().count() == 1)
            && previous.get(..at) == name.get(..at)
            && previous.get(at..) == name.get(end..);
        let merge = typing
            && self.writing.typing.is_some_and(|(field, cursor, time)| {
                field == Field::Name && cursor == at && now.duration_since(time) < UNDO_GROUP
            });
        if self.commit_edit(
            |document| match section {
                None => document.title = name.clone(),
                Some(id) => {
                    if let Some(heading) = document.blocks.iter_mut().find(|block| block.id == id) {
                        // A section name is a plain title, not a second source fragment.
                        heading.text = name.clone();
                        heading.marks.clear();
                    }
                }
            },
            before.clone(),
            merge,
            cx,
        ) {
            self.writing.editors.name_text = name;
            self.writing.editors.name_selection = after.selection.clone();
            self.writing.typing = typing.then_some((Field::Name, end, now));
            self.record_after(after);
            true
        } else {
            let committed = self.writing.editors.name_text.as_str();
            self.section_name_input().update(cx, |input, cx| {
                input.set_value(committed, window, cx);
                input.set_selected_range_with_direction(
                    before.selection.range,
                    before.selection.reversed,
                    cx,
                );
            });
            self.writing.reset_context();
            false
        }
    }

    fn flush_section_edits(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Input effects can be queued in the same update as navigation. Publish
        // committed text before dropping the old editor; never publish IME preedit.
        let source = self.source_editor().update(cx, |input, cx| {
            if input.marked_text_range(window, cx).is_some() {
                return None;
            }
            Some(input.text().clone())
        });
        if let Some(source) = source
            && !source.bytes().eq(self.writing.editors.source_text.bytes())
            && !self.store_source(source.to_string(), None, window, cx)
        {
            return false;
        }
        self.name_edited(window, cx)
    }

    fn change_section(
        &mut self,
        section: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_section() == section {
            return;
        }
        let previous = self.body_bookmark(cx);
        self.writing.positions.insert(previous.section, previous);
        self.writing.section = section;
        self.writing.renaming = false;
        self.writing.reset_context();
        self.writing.editors = SectionEditors::new(
            self.history.document(),
            section,
            &self.writing.completion,
            window,
            cx,
        );
        if let Some(bookmark) = self.writing.positions.get(&section).cloned() {
            self.apply_section_selection(&bookmark, false, window, cx);
        }
        cx.notify();
    }

    pub(super) fn select_section(
        &mut self,
        section: Option<Uuid>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.edits_blocked()
            || self.history.document().section_source(section).is_none()
        {
            return;
        }
        if section != self.selected_section() && !self.flush_section_edits(window, cx) {
            return;
        }
        if self.target != EditTarget::Body {
            self.set_target(EditTarget::Body, false, window, cx);
        }
        self.change_section(section, window, cx);
        if focus {
            self.focus_body(window, cx);
        }
    }

    pub(super) fn jump_to_section(
        &mut self,
        section: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.edits_blocked() {
            return;
        }
        self.select_section(section, true, window, cx);
        if self.selected_section() == section {
            self.active_page = WorkspacePage::Editor;
            self.sections.show(section, cx);
            cx.notify();
        }
    }

    /// Opens the section that owns a located source range and places the cursor
    /// at the end of the double-clicked word when one was hit, else at the
    /// range's start.
    pub(super) fn jump_to_located(
        &mut self,
        range: Range<usize>,
        word: Option<&str>,
        progress: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.edits_blocked() || !self.flush_section_edits(window, cx) {
            return;
        }
        let document = self.history.document();
        let generated = document.generate();
        let expected = range.start + ((range.end - range.start) as f32 * progress) as usize;
        let caret = word.map_or(range.start, |word| {
            find_word_caret(&generated.source, range.clone(), word, expected)
        });
        let Some((section, cursor)) = document.locate_generated_offset(&generated, caret) else {
            return;
        };
        self.jump_to_section(section, window, cx);
        if self.selected_section() != section {
            return;
        }
        self.source_editor().update(cx, |input, cx| {
            input.set_selected_range_with_direction(cursor..cursor, false, cx);
        });
    }

    pub(super) fn add_section_child(
        &mut self,
        parent: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.edits_blocked() || !self.flush_section_edits(window, cx) {
            return;
        }
        let document = self.history.document();
        let Some((index, kind)) = child_insertion(document, parent) else {
            return;
        };
        let blank = parent.is_none()
            && matches!(document.blocks.as_slice(), [block] if block.kind == BlockKind::Paragraph && block.text.is_empty());
        let block = Block::new(kind);
        let id = if blank {
            document.blocks[0].id
        } else {
            block.id
        };
        let before = self.focused_bookmark(window, cx);
        if self.commit_edit(
            |document| {
                if blank {
                    document.blocks[0].kind = kind;
                } else {
                    document.blocks.insert(index, block);
                }
            },
            before,
            false,
            cx,
        ) {
            self.rename_section(Some(id), window, cx);
            self.record_after(self.name_bookmark(cx));
        }
    }

    pub(super) fn move_section(
        &mut self,
        section: Uuid,
        target: SectionDrop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.edits_blocked() || !self.flush_section_edits(window, cx) {
            return;
        }
        // Publishing queued source edits may change the block indices.
        let Some(plan) = SectionMove::plan(self.history.document(), section, target) else {
            return;
        };
        let before = self.focused_bookmark(window, cx);
        if self.commit_edit(|document| plan.apply(document), before, false, cx) {
            self.sections
                .reveal_moved(section, self.selected_section(), cx);
        }
    }

    pub(super) fn remove_section(
        &mut self,
        section: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.edits_blocked() || !self.flush_section_edits(window, cx) {
            return;
        }
        let document = self.history.document();
        let Some(branch) = section_branch(document, section) else {
            return;
        };
        let removes_active = self.selected_section().is_some_and(|active| {
            document.blocks[branch.clone()]
                .iter()
                .any(|block| block.id == active)
        });
        let parent = section_parent(document, branch.start);
        let before = self.focused_bookmark(window, cx);
        if self.commit_edit(
            |document| {
                document.blocks.drain(branch);
            },
            before,
            false,
            cx,
        ) && removes_active
        {
            // Edits were flushed before the deletion. Do not flush the now-removed
            // editor again while switching to the surviving parent.
            if self.target != EditTarget::Body {
                self.set_target(EditTarget::Body, false, window, cx);
            }
            self.change_section(parent, window, cx);
            self.sections.show(parent, cx);
            if self.active_page == WorkspacePage::Editor {
                self.focus_body(window, cx);
            }
            self.record_after(self.body_bookmark(cx));
        }
    }

    fn restore_editor(
        &mut self,
        mut bookmark: Bookmark,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .history
            .document()
            .section_source(bookmark.section)
            .is_none()
        {
            bookmark.section = None;
        }
        self.change_section(bookmark.section, window, cx);
        self.writing.renaming = false;
        self.writing.reset_context();
        let source = self
            .history
            .document()
            .section_source(bookmark.section)
            .unwrap_or_default();
        let name = section_name(self.history.document(), bookmark.section);
        if !self
            .source_editor()
            .read(cx)
            .text()
            .bytes()
            .eq(source.bytes())
        {
            self.source_editor()
                .update(cx, |input, cx| input.set_value(source.as_str(), window, cx));
        }
        if !self
            .section_name_input()
            .read(cx)
            .text()
            .bytes()
            .eq(name.bytes())
        {
            self.section_name_input()
                .update(cx, |input, cx| input.set_value(name.as_str(), window, cx));
        }
        self.writing.editors.source_text = source;
        self.writing.editors.name_text = name;
        self.sections.show(bookmark.section, cx);
        match bookmark.field {
            Field::Details(target) => {
                self.set_target(target, true, window, cx);
                if let Some((field, _)) = &self.metadata {
                    field.update(cx, |input, cx| {
                        input.set_selected_range_with_direction(
                            bookmark.selection.range,
                            bookmark.selection.reversed,
                            cx,
                        );
                        input.set_scroll_offset(bookmark.scroll, cx);
                    });
                }
            }
            _ => {
                if self.target != EditTarget::Body {
                    self.set_target(EditTarget::Body, false, window, cx);
                }
                self.apply_section_selection(&bookmark, true, window, cx);
            }
        }
        cx.notify();
    }

    fn apply_section_selection(
        &mut self,
        bookmark: &Bookmark,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Selection { range, reversed } = &bookmark.selection;
        match bookmark.field {
            Field::Name if self.can_rename_section(bookmark.section) => {
                self.writing.renaming |= focus;
                self.section_name_input().update(cx, |input, cx| {
                    input.set_selected_range_with_direction(range.clone(), *reversed, cx);
                    if focus {
                        input.focus(window, cx);
                    }
                });
                self.writing.editors.name_selection = self.name_bookmark(cx).selection;
            }
            Field::Name if focus => self.focus_body(window, cx),
            Field::Source => {
                self.source_editor().update(cx, |input, cx| {
                    input.set_selected_range_with_direction(range.clone(), *reversed, cx);
                    input.set_scroll_offset(bookmark.scroll, cx);
                    if focus {
                        input.focus(window, cx);
                    }
                });
                self.writing.editors.source_selection = self.body_bookmark(cx).selection;
            }
            _ => {}
        }
    }

    pub(super) fn history_step(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.edits_blocked()
            || (self.writing.renaming && !self.flush_section_edits(window, cx))
        {
            return;
        }
        let previous = self.history.document().latex_project.clone();
        if !(if redo {
            self.history.redo()
        } else {
            self.history.undo()
        }) {
            return;
        }
        let bookmark = if redo {
            self.writing.redo.pop_back().map(|step| {
                let bookmark = step.after.clone();
                self.writing.undo.push_back(step);
                bookmark
            })
        } else {
            self.writing.undo.pop_back().map(|step| {
                let bookmark = step.before.clone();
                self.writing.redo.push_back(step);
                bookmark
            })
        }
        .unwrap_or_else(|| self.focused_bookmark(window, cx));
        self.settings_panel
            .sync(self.history.document().settings, window, cx);
        self.document_changed(cx);
        if crate::latex_project::Bundle::same_assets(
            previous.as_deref(),
            self.history.document().latex_project.as_deref(),
        ) {
            self.recheck_preview_bundle(window, cx);
        } else {
            self.pause_for_asset_trust(cx);
        }
        self.restore_editor(bookmark, window, cx);
    }

    fn track_completion_backspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cursor = self.source_editor().update(cx, |editor, cx| {
            let cursor = editor.cursor();
            (editor.completion_menu_state().open
                && cursor != 0
                && editor.selected_range().is_empty()
                && editor.focus_handle(cx).is_focused(window)
                && editor.marked_text_range(window, cx).is_none())
            .then_some(cursor)
        });
        if cursor.is_none() {
            return;
        }
        self.writing.editors.completion_backspace = cursor;

        // Kit handles deletion and emits its edit in the bubble phase. Clear unused
        // intent after that event, which is queued after our first deferred callback.
        cx.defer_in(window, |_, window, cx| {
            cx.defer_in(window, |view, _, _| {
                view.writing.editors.completion_backspace = None
            });
        });
    }

    fn accept_source_completion(&self, action: Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.source_editor().update(cx, |editor, cx| {
            editor.route_overlay_action(Box::new(action), window, cx)
        }) {
            // Kit's menu propagates Enter; consume it so the IME can't also insert a newline.
            cx.stop_propagation();
        }
    }

    fn source_context(&self, readonly: bool, cx: &mut Context<Self>) -> gpui_kit::Div {
        let section = self.selected_section();
        let entry_file = self
            .history
            .document()
            .imported_latex()
            .filter(|_| section.is_none());
        // Match Kit's single-line input, including its 1px border in the display inset.
        let title_inset = Size::Medium.input_px() + px(1.);
        let line_height = rems(1.25);
        let title = div()
            .w_full()
            .min_w_0()
            .h_8()
            .flex_shrink_0()
            .text_sm()
            .line_height(line_height)
            .font_weight(FontWeight::MEDIUM);
        if let Some(bundle) = entry_file {
            return title
                .debug_selector(|| "section-location".into())
                .flex()
                .items_center()
                .px(title_inset)
                .child(Label::new(bundle.main().to_owned()).min_w_0().truncate());
        }

        let input_id = self.section_name_input().entity_id();
        if self.writing.renaming {
            return title
                .debug_selector(|| "section-name".into())
                .capture_action(cx.listener(move |view, _: &Escape, window, cx| {
                    // Escape exits rename mode without rolling back committed title edits.
                    if input_id == view.section_name_input().entity_id()
                        && view.finish_section_rename(true, window, cx)
                    {
                        cx.stop_propagation();
                    }
                }))
                .child(
                    Input::new(self.section_name_input())
                        .with_size(Size::Medium)
                        .readonly(readonly)
                        .aria_label(if section.is_some() {
                            "Section name"
                        } else {
                            "Document name"
                        }),
                );
        }

        let name = self.writing.editors.name_text.as_str();
        let name = if name.trim().is_empty() {
            match section.and_then(|id| self.sections.kind(id)) {
                Some(BlockKind::Subheading) => "Untitled subsection",
                Some(BlockKind::Subsubheading) => "Untitled subsubsection",
                _ if section.is_some() => "Untitled section",
                _ => "Untitled document",
            }
        } else {
            name
        };
        title.child(
            Button::new("rename-section")
                .debug_selector(|| "rename-section".into())
                .ghost()
                .with_size(Size::Medium)
                .size_full()
                .px(title_inset)
                .line_height(line_height)
                .child(div().w_full().truncate().child(name.to_owned()))
                .accessibility_label(if section.is_some() {
                    format!("Rename section: {name}")
                } else {
                    format!("Rename document: {name}")
                })
                .disabled(readonly)
                .on_click(cx.listener(move |view, _, window, cx| {
                    if input_id == view.section_name_input().entity_id() {
                        view.rename_section(section, window, cx);
                    }
                })),
        )
    }

    pub(super) fn writing_surface(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let readonly = self.projects.edits_blocked();
        let details = self.target != EditTarget::Body;
        let weak = cx.entity().downgrade();
        div()
            .id("section-writing")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .capture_action(cx.listener(|view, _: &Undo, window, cx| {
                view.history_step(false, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|view, _: &Redo, window, cx| {
                view.history_step(true, window, cx);
                cx.stop_propagation();
            }))
            .when(!details, |pane| {
                let editor_id = self.source_editor().entity_id();
                let menu_workspace = weak.clone();
                pane.child(self.source_context(readonly, cx)).child(
                    div()
                        .id("section-source")
                        .debug_selector(|| "section-source".into())
                        .flex_1()
                        .min_h_0()
                        .capture_action(cx.listener(|view, _: &InsertCitation, window, cx| {
                            view.open_citation_picker(window, cx);
                            cx.stop_propagation();
                        }))
                        .when(!readonly, |source| {
                            source
                                .on_drag_move(cx.listener(
                                    move |view, _: &DragMoveEvent<ReferenceDrag>, window, cx| {
                                        view.show_source_drop(editor_id, true, window, cx);
                                    },
                                ))
                                .on_drag_move(cx.listener(
                                    move |view, event: &DragMoveEvent<AssetDrag>, window, cx| {
                                        let allowed = view.has_asset_drag(event.drag(cx));
                                        view.show_source_drop(editor_id, allowed, window, cx);
                                    },
                                ))
                                .on_drag_move(cx.listener(
                                    move |view,
                                          event: &DragMoveEvent<ExternalPaths>,
                                          window,
                                          cx| {
                                        view.show_source_drop(
                                            editor_id,
                                            !event.drag(cx).paths().is_empty(),
                                            window,
                                            cx,
                                        );
                                    },
                                ))
                                .on_drop(cx.listener(
                                    move |view, drag: &ReferenceDrag, window, cx| {
                                        view.drop_reference(editor_id, drag, window, cx);
                                    },
                                ))
                                .on_drop(cx.listener(move |view, drag: &AssetDrag, window, cx| {
                                    if view.has_asset_drag(drag)
                                        && let Some((target, _)) =
                                            view.locate_source_drop(editor_id, window, cx)
                                    {
                                        match asset_insertion(&drag.path) {
                                            Ok(source) => {
                                                view.insert_source_drop(
                                                    target, &source, None, window, cx,
                                                );
                                            }
                                            Err(error) => {
                                                view.projects.notice = Some(error);
                                                cx.notify();
                                            }
                                        }
                                    }
                                }))
                                .on_drop(cx.listener(
                                    move |view, paths: &ExternalPaths, window, cx| {
                                        if let Some((target, _)) =
                                            view.locate_source_drop(editor_id, window, cx)
                                        {
                                            view.drop_asset_files(paths, Some(target), window, cx);
                                        }
                                    },
                                ))
                        })
                        .capture_action(cx.listener(|view, _: &Backspace, window, cx| {
                            view.track_completion_backspace(window, cx);
                        }))
                        .capture_action(cx.listener(|view, action: &Enter, window, cx| {
                            view.accept_source_completion(action.clone(), window, cx);
                        }))
                        .capture_action(cx.listener(|view, _: &IndentInline, window, cx| {
                            view.accept_source_completion(
                                Enter {
                                    secondary: false,
                                    shift: false,
                                },
                                window,
                                cx,
                            );
                        }))
                        .child(
                            Editor::new(self.source_editor())
                                .h(relative(1.))
                                .w_full()
                                .border_color(cx.theme().border)
                                // Kit's deferred popup is a flex sibling; its gap steals text width.
                                .gap_0()
                                .readonly(readonly)
                                .aria_label("LaTeX source")
                                .context_menu(move |menu, _, cx| {
                                    let Some(workspace) = menu_workspace.upgrade() else {
                                        return menu;
                                    };
                                    let view = workspace.read(cx);
                                    let locked = view.projects.edits_blocked();
                                    let has_selection =
                                        !view.source_editor().read(cx).selected_range().is_empty();
                                    menu.menu_with_icon_disabled(
                                        "Insert citation…",
                                        IconName::Quote,
                                        locked,
                                        Box::new(InsertCitation),
                                    )
                                    .separator()
                                    .menu_with_icon_disabled(
                                        "Undo",
                                        IconName::Undo2,
                                        locked || !view.history.can_undo(),
                                        Box::new(Undo),
                                    )
                                    .menu_with_icon_disabled(
                                        "Redo",
                                        IconName::Redo2,
                                        locked || !view.history.can_redo(),
                                        Box::new(Redo),
                                    )
                                    .separator()
                                    .menu_with_icon_disabled(
                                        "Cut",
                                        IconName::Scissors,
                                        locked || !has_selection,
                                        Box::new(Cut),
                                    )
                                    .menu_with_icon_disabled(
                                        "Copy",
                                        IconName::Copy,
                                        !has_selection,
                                        Box::new(Copy),
                                    )
                                    .menu_with_icon_disabled(
                                        "Paste",
                                        IconName::Clipboard,
                                        locked,
                                        Box::new(Paste),
                                    )
                                    .menu_with_icon(
                                        "Select All",
                                        IconName::ScanLine,
                                        Box::new(SelectAll),
                                    )
                                })
                                .on_paste(move |clipboard, _, cx| {
                                    if clipboard
                                        .text()
                                        .is_none_or(|text| text.len() <= MAX_SOURCE_BYTES)
                                    {
                                        return false;
                                    }
                                    let _ = weak.update(cx, |view, cx| {
                                        view.projects.notice =
                                            Some("Paste at most 2 MiB of LaTeX at a time.".into());
                                        cx.notify();
                                    });
                                    true
                                }),
                        )
                        .when_some(
                            self.source_drop_caret(cx).filter(|_| !readonly),
                            |source, (mouse, caret)| {
                                let color = cx.theme().foreground;
                                source.relative().child(
                                    canvas(
                                        |_, _, _| (),
                                        move |bounds, (), window, cx| {
                                            if cx.has_active_drag()
                                                && window.mouse_position() == mouse
                                                && bounds.contains(&caret.origin)
                                            {
                                                window.paint_quad(fill(
                                                    Bounds::new(
                                                        caret.origin,
                                                        size(px(2.), caret.size.height),
                                                    ),
                                                    color,
                                                ));
                                            }
                                        },
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                            },
                        ),
                )
            })
            .when(details, |pane| {
                let (input, _) = self.metadata.as_ref().expect("details field");
                let author = self.target == EditTarget::Author;
                pane.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(self.metadata_controls(cx))
                        .child(
                            Button::new("section-details")
                                .debug_selector(|| "section-details".into())
                                .ghost()
                                .icon(IconName::ArrowLeft)
                                .label("Back to source")
                                .disabled(readonly)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.set_target(EditTarget::Body, true, window, cx);
                                })),
                        ),
                )
                .child(
                    Label::new(if author {
                        "The author shown in the typeset document."
                    } else {
                        "LaTeX to include before the document body."
                    })
                    .text_sm()
                    .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .min_h_0()
                        .when(author, |field| field.h(px(64.)))
                        .when(!author, |field| field.flex_1())
                        .child(
                            Textarea::new(input)
                                .h(relative(1.))
                                .w_full()
                                .readonly(readonly)
                                .aria_label(self.target.label()),
                        ),
                )
            })
    }
}
