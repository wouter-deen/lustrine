use std::{cell::Cell, path::Path};

use gpui_kit::{
    App, AppContext as _, Context, Focusable as _, Global, InteractiveElement as _, KeyBinding,
    ParentElement as _, Styled as _, Subscription, Task, WeakEntity, Window,
    base::actions::{SelectDown, SelectUp},
    component::{
        ActiveTheme as _, IndexPath, WindowExt as _,
        dialog::DialogEntrance,
        list::{List, ListDelegate, ListItem, ListState},
    },
    div, px,
};
use uuid::Uuid;

use super::{
    Workspace,
    launcher::{Screen, project_title},
};
use crate::document::{BlockKind, Document};

const KEY_CONTEXT: &str = "LustrineOutlineSearch";

struct OutlineSearchBindings;
impl Global for OutlineSearchBindings {}

fn bind_keys(cx: &mut App) {
    if !cx.has_global::<OutlineSearchBindings>() {
        cx.set_global(OutlineSearchBindings);
        // Give the list arrows priority over the single-line input's cursor actions.
        let context = Some("LustrineOutlineSearch > Input");
        cx.bind_keys([
            KeyBinding::new("up", SelectUp, context),
            KeyBinding::new("down", SelectDown, context),
        ]);
    }
}

#[derive(Clone, Copy)]
enum OutlineKind {
    Document,
    Section,
    Subsection,
    Subsubsection,
}

impl OutlineKind {
    fn heading(kind: BlockKind) -> Option<Self> {
        match kind {
            BlockKind::Heading => Some(Self::Section),
            BlockKind::Subheading => Some(Self::Subsection),
            BlockKind::Subsubheading => Some(Self::Subsubsection),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Document => "Document",
            Self::Section => "Section",
            Self::Subsection => "Subsection",
            Self::Subsubsection => "Subsubsection",
        }
    }

    fn indent(self) -> f32 {
        match self {
            Self::Document | Self::Section => 8.,
            Self::Subsection => 20.,
            Self::Subsubsection => 32.,
        }
    }
}

struct OutlineEntry {
    section: Option<Uuid>,
    title: String,
    filename: Option<String>,
    kind: OutlineKind,
}

impl OutlineEntry {
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.title.to_lowercase().contains(query)
            || self
                .filename
                .as_ref()
                .is_some_and(|name| name.to_lowercase().contains(query))
    }
}

fn outline_entries(document: &Document, path: Option<&Path>) -> Vec<OutlineEntry> {
    let filename = document.imported_latex().map(|bundle| {
        // Bundle paths are slash-separated, independent of the host platform.
        bundle.main().rsplit('/').next().unwrap_or(bundle.main())
    });
    let title = match document.title.trim() {
        "" => filename.unwrap_or_else(|| project_title("", path)),
        title => title,
    };
    let root = OutlineEntry {
        section: None,
        title: title.into(),
        filename: filename.filter(|name| *name != title).map(str::to_owned),
        kind: OutlineKind::Document,
    };
    std::iter::once(root)
        .chain(document.blocks.iter().filter_map(|block| {
            let kind = OutlineKind::heading(block.kind)?;
            let title = match (block.text.trim(), kind) {
                ("", OutlineKind::Section) => "Untitled section",
                ("", OutlineKind::Subsection) => "Untitled subsection",
                ("", OutlineKind::Subsubsection) => "Untitled subsubsection",
                (title, _) => title,
            };
            Some(OutlineEntry {
                section: Some(block.id),
                title: title.into(),
                filename: None,
                kind,
            })
        }))
        .collect()
}

#[derive(Clone, Copy)]
struct OutlineTarget {
    session: u64,
    document: Uuid,
}

impl OutlineTarget {
    fn is_current(self, view: &Workspace) -> bool {
        view.screen == Screen::Editing
            && !view.projects.edits_blocked()
            && self.session == view.session
            && self.document == view.history.document().id
    }
}

struct OutlineSearch {
    workspace: WeakEntity<Workspace>,
    target: OutlineTarget,
    entries: Vec<OutlineEntry>,
    matches: Vec<usize>,
    selected: Option<IndexPath>,
    _workspace_updates: Subscription,
}

impl OutlineSearch {
    fn is_current(&self, cx: &App) -> bool {
        self.workspace
            .upgrade()
            .is_some_and(|view| self.target.is_current(view.read(cx)))
    }

    fn entry(&self, index: IndexPath) -> Option<&OutlineEntry> {
        self.matches
            .get(index.row)
            .map(|&entry| &self.entries[entry])
    }
}

impl ListDelegate for OutlineSearch {
    type Item = ListItem;

    fn items_count(&self, _: usize, cx: &App) -> usize {
        if self.is_current(cx) {
            self.matches.len()
        } else {
            0
        }
    }

    fn perform_search(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        let query = query.trim().to_lowercase();
        self.matches.clear();
        self.matches.extend(
            self.entries
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| entry.matches(&query).then_some(index)),
        );
        // Kit's initial selection is based on the previous render's row count.
        // Reset it against the new results, including when leaving an empty list.
        cx.defer_in(window, |list, window, cx| {
            let first = (list.delegate().items_count(0, cx) > 0).then_some(IndexPath::default());
            list.set_selected_index(first, window, cx);
            cx.notify();
        });
        Task::ready(())
    }

    fn render_item(
        &mut self,
        index: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let entry = self.entry(index)?;
        let selector = entry.section.map_or_else(
            || "outline-search-root".into(),
            |id| format!("outline-search-result-{id}"),
        );
        let label = match &entry.filename {
            Some(filename) => format!("{} · {filename}", entry.title),
            None => entry.title.clone(),
        };
        let kind = entry.kind.label();
        Some(
            ListItem::new(selector.clone())
                .debug_selector(move || selector)
                .accessibility_label(format!("{label}, {kind}"))
                .h(px(32.))
                .pl(px(entry.kind.indent()))
                .rounded_md()
                .cursor_pointer()
                .text_sm()
                .child(div().min_w_0().flex_1().truncate().child(label))
                .child(
                    div()
                        .flex_shrink_0()
                        .pl_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(kind),
                ),
        )
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl gpui_kit::IntoElement {
        let (selector, message) = if self.is_current(cx) {
            ("outline-search-empty", "No titles match your search.")
        } else {
            (
                "outline-search-unavailable",
                "This document is no longer available for search.",
            )
        };
        div()
            .debug_selector(move || selector.into())
            .p_3()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(message)
    }

    fn set_selected_index(
        &mut self,
        index: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = index;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(entry) = self.selected.and_then(|index| self.entry(index)) else {
            return;
        };
        let section = entry.section;
        let _ =
            self.workspace.update(cx, |view, cx| {
                if self.target.is_current(view)
                    && section.is_none_or(|id| {
                        view.history.document().blocks.iter().any(|block| {
                            block.id == id && OutlineKind::heading(block.kind).is_some()
                        })
                    })
                {
                    window.close_dialog(cx);
                    view.jump_to_section(section, window, cx);
                }
            });
    }
}

impl Workspace {
    pub(super) fn open_outline_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen != Screen::Editing || self.projects.edits_blocked() {
            return;
        }
        bind_keys(cx);
        let workspace = cx.entity();
        let document = self.history.document();
        let scope = if document.imported_latex().is_some() {
            "Search the document title, main .tex filename, and section headings in this project."
        } else {
            "Search the document title and section headings in this project only."
        };
        let entries = outline_entries(document, self.projects.path.as_deref());
        let target = OutlineTarget {
            session: self.session,
            document: document.id,
        };
        let list = cx.new(|cx| {
            let mut list = ListState::new(
                OutlineSearch {
                    workspace: workspace.downgrade(),
                    target,
                    matches: (0..entries.len()).collect(),
                    entries,
                    selected: None,
                    _workspace_updates: cx.observe(&workspace, |_, _, cx| cx.notify()),
                },
                window,
                cx,
            )
            .searchable(true);
            list.set_selected_index(Some(IndexPath::default()), window, cx);
            list
        });
        let initial_focus = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                list.focus_handle(cx).focus(window, cx);
            }
            dialog
                .centered()
                .entrance(DialogEntrance::None)
                .title("Find a section")
                .child(
                    div()
                        .id("outline-search")
                        .debug_selector(|| "outline-search".into())
                        .key_context(KEY_CONTEXT)
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(scope),
                        )
                        .child(
                            div()
                                .debug_selector(|| "outline-search-results".into())
                                .h(px(264.).min(window.viewport_size().height * 0.44))
                                .child(List::new(&list).search_placeholder("Search titles…")),
                        ),
                )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Block;

    #[test]
    fn only_root_and_heading_titles_are_searchable_in_document_order() {
        let mut document = Document::new();
        document.title = "Writing Notes".into();
        document.blocks = [
            (BlockKind::RawLatex, "needle in body"),
            (BlockKind::Heading, " Première Étude "),
            (BlockKind::Subheading, "   "),
            (BlockKind::Subsubheading, "Detailed Results"),
        ]
        .map(|(kind, text)| Block {
            text: text.into(),
            ..Block::new(kind)
        })
        .into();

        let entries = outline_entries(&document, None);
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.section)
                .collect::<Vec<_>>(),
            [
                None,
                Some(document.blocks[1].id),
                Some(document.blocks[2].id),
                Some(document.blocks[3].id)
            ]
        );
        assert_eq!(entries[2].title, "Untitled subsection");
        for (query, expected) in [
            ("notes", 1),
            ("étude", 1),
            ("detailed", 1),
            ("needle", 0),
            ("", 4),
        ] {
            assert_eq!(
                entries.iter().filter(|entry| entry.matches(query)).count(),
                expected,
                "{query:?}"
            );
        }
    }
}
