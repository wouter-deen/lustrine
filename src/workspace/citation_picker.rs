use std::{cell::Cell, ops::Range, rc::Rc};

use gpui_kit::{
    App, AppContext as _, Context, Div, Entity, EntityId, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollStrategy, Styled as _, Subscription,
    UniformListScrollHandle, WeakEntity, Window,
    component::{
        ActiveTheme as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{DialogEntrance, DialogFooter},
        input::{Input, InputEvent, InputState},
        label::Label,
        scroll::{ScrollableElement as _, ScrollbarAxis},
    },
    div, px, uniform_list,
};

use super::{EditTarget, Workspace};

pub(super) struct CitationChoice {
    pub(super) key: String,
    pub(super) title: String,
    pub(super) author: String,
    pub(super) year: String,
}

impl CitationChoice {
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || [&self.key, &self.title, &self.author, &self.year]
                .into_iter()
                .any(|field| field.to_lowercase().contains(query))
    }
}

pub(super) fn valid_citation_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_:./+".contains(&byte))
}

struct CitationTarget {
    editor: EntityId,
    revision: u64,
    range: Range<usize>,
    reversed: bool,
}

impl CitationTarget {
    fn capture(view: &Workspace, cx: &App) -> Self {
        let source = view.source_editor();
        let editor = source.read(cx);
        Self {
            editor: source.entity_id(),
            revision: view.history.revision(),
            range: editor.selected_range(),
            reversed: editor.is_selection_reversed(),
        }
    }

    fn is_current(&self, view: &Workspace, cx: &App) -> bool {
        let source = view.source_editor();
        let editor = source.read(cx);
        // A section or project switch recreates the editor, even when re-opening
        // the same document. Revision and selection protect changes within it.
        view.target == EditTarget::Body
            && !view.projects.edits_blocked()
            && self.editor == source.entity_id()
            && self.revision == view.history.revision()
            && self.range == editor.selected_range()
            && self.reversed == editor.is_selection_reversed()
    }
}

struct CitationPicker {
    workspace: WeakEntity<Workspace>,
    target: CitationTarget,
    choices: Rc<Vec<CitationChoice>>,
    search: Entity<InputState>,
    scroll: UniformListScrollHandle,
    _events: [Subscription; 3],
}

impl CitationPicker {
    fn insert(&self, key: &str, window: &mut Window, cx: &mut App) {
        let _ = self.workspace.update(cx, |view, cx| {
            if self.target.is_current(view, cx) {
                window.close_dialog(cx);
                view.insert_citation(key, window, cx);
            }
        });
    }

    fn row(choice: &CitationChoice, picker: &WeakEntity<Self>, cx: &App) -> Div {
        let title = if choice.title.is_empty() {
            &choice.key
        } else {
            &choice.title
        };
        let byline = [&choice.author, &choice.year, &choice.key]
            .into_iter()
            .filter(|field| !field.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ");
        let key = choice.key.clone();
        let picker = picker.clone();
        div()
            .h(px(52.))
            .flex()
            .items_center()
            .gap_3()
            .pr_3()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().truncate().child(title.clone()))
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(byline),
                    ),
            )
            .child(
                Button::new(format!("insert-citation-{key}"))
                    .debug_selector({
                        let key = key.clone();
                        move || format!("insert-citation-{key}")
                    })
                    .small()
                    .ghost()
                    .label("Insert")
                    .accessibility_label(format!("Insert citation {key}"))
                    .on_click(move |_, window, cx| {
                        if let Some(picker) = picker.upgrade() {
                            picker.update(cx, |picker, cx| picker.insert(&key, window, cx));
                        }
                    }),
            )
    }
}

impl Render for CitationPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = div()
            .id("citation-picker")
            .debug_selector(|| "citation-picker".into())
            .flex()
            .flex_col()
            .gap_2();
        if !self
            .workspace
            .upgrade()
            .is_some_and(|workspace| self.target.is_current(workspace.read(cx), cx))
        {
            return panel.child(Label::new(
                "The writing target has changed. Close this picker and open it again from the editor.",
            ));
        }
        let panel = panel.child(
            Input::new(&self.search)
                .cleanable(true)
                .aria_label("Search references"),
        );
        let query = self.search.read(cx).value().trim().to_lowercase();
        let matches: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| choice.matches(&query))
            .map(|(index, _)| index)
            .collect();
        if matches.is_empty() {
            let message = if self.choices.is_empty() {
                "No citable references in this document."
            } else {
                "No references match your search."
            };
            return panel.child(Label::new(message));
        }

        let picker = cx.entity().downgrade();
        let choices = self.choices.clone();
        panel.child(
            div()
                .h((px(52.) * matches.len() as f32).min(window.viewport_size().height * 0.46))
                .overflow_hidden()
                .child(
                    uniform_list("citation-results", matches.len(), move |range, _, cx| {
                        matches[range]
                            .iter()
                            .map(|&index| Self::row(&choices[index], &picker, cx))
                            .collect()
                    })
                    .size_full()
                    .track_scroll(&self.scroll),
                )
                .scrollbar(&self.scroll, ScrollbarAxis::Vertical),
        )
    }
}

impl Workspace {
    pub(super) fn open_citation_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.target != EditTarget::Body || self.projects.edits_blocked() {
            return;
        }
        let workspace = cx.entity();
        let source = self.source_editor().clone();
        let target = CitationTarget::capture(self, cx);
        let mut choices = self.citation_choices();
        choices.retain(|choice| valid_citation_key(&choice.key));
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Key, title, author, or year"));
        let picker = cx.new(|cx: &mut Context<CitationPicker>| CitationPicker {
            workspace: workspace.downgrade(),
            target,
            choices: Rc::new(choices),
            search: search.clone(),
            scroll: UniformListScrollHandle::new(),
            _events: [
                cx.observe(&workspace, |_, _, cx| cx.notify()),
                cx.observe(&source, |_, _, cx| cx.notify()),
                cx.subscribe(&search, |picker, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        picker.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
                        cx.notify();
                    }
                }),
            ],
        });
        let initial_focus = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                search.focus_handle(cx).focus(window, cx);
            }
            dialog
                .centered()
                .entrance(DialogEntrance::None)
                .title("Insert citation")
                .child(picker.clone())
                .footer(
                    DialogFooter::new().child(
                        Button::new("cancel-citation-picker")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn citation_replaces_the_selection_and_undo_restores_it(app: &mut gpui::TestAppContext) {
        use super::super::{InstalledCatalog, Projects};
        use crate::document::Document;

        app.background_executor.allow_parking();
        let data = tempfile::tempdir().unwrap();
        let (window, workspace) = app.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(Default::default(), cx, |window, cx| {
                cx.new(|cx| {
                    Workspace::with_projects(
                        Projects::in_directory(data.path().into()),
                        InstalledCatalog::default(),
                        window,
                        cx,
                    )
                })
            })
            .unwrap()
        });
        let mut cx = gpui::VisualTestContext::from_window(window, app);
        let mut document = Document::new();
        document.replace_section_source(None, "aé🦀b".into());
        cx.update(|window, cx| {
            workspace.update(cx, |view, cx| {
                view.replace_document(document.clone(), window, cx);
                let source = view.source_editor().clone();
                let stale = CitationTarget::capture(view, cx);
                source.update(cx, |editor, cx| {
                    editor.set_selected_range_with_direction(1..7, true, cx);
                });
                assert!(!stale.is_current(view, cx));
                assert!(CitationTarget::capture(view, cx).is_current(view, cx));
                view.insert_citation("bad,key", window, cx);
                assert_eq!(source.read(cx).value().as_ref(), "aé🦀b");
                view.insert_citation("smith2024", window, cx);
            });
        });
        cx.update(|window, cx| {
            workspace.update(cx, |view, cx| {
                assert_eq!(
                    view.history.document().section_source(None).as_deref(),
                    Some(r"a\cite{smith2024}b"),
                );
                let source = view.source_editor().clone();
                let after = CitationTarget::capture(view, cx);
                assert_eq!(after.range, 17..17);
                view.history_step(false, window, cx);
                assert!(!after.is_current(view, cx));
                assert_eq!(source.read(cx).selected_range(), 1..7);
                assert!(source.read(cx).is_selection_reversed());
                assert_eq!(source.read(cx).value().as_ref(), "aé🦀b");
                let before_reopen = CitationTarget::capture(view, cx);
                view.replace_document(document, window, cx);
                assert!(!before_reopen.is_current(view, cx));
            });
        });
    }

    #[test]
    fn citation_keys_only_allow_literal_key_characters() {
        for key in ["smith2024", "Jones_Smith:1995-a.b", "10.1234/abc+def"] {
            assert!(valid_citation_key(key), "{key:?}");
        }
        for key in [
            "", "a b", "a\nb", "a,b", "a%", "a}", "{a", r"a\b", "a#", "é",
        ] {
            assert!(!valid_citation_key(key), "{key:?}");
        }
    }

    #[test]
    fn citation_search_matches_key_and_metadata() {
        let choice = CitationChoice {
            key: "RD2024".into(),
            title: "Writing Systems".into(),
            author: "René Dupont".into(),
            year: "2024".into(),
        };
        for query in ["", "rd20", "systems", "rené", "2024"] {
            assert!(choice.matches(query), "{query:?}");
        }
        assert!(!choice.matches("unrelated"));
    }
}
