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
    lowercase_source: String,
}

impl OutlineEntry {
    fn matches_label(&self, query: &str) -> bool {
        self.title.to_lowercase().contains(query)
            || self
                .filename
                .as_ref()
                .is_some_and(|name| name.to_lowercase().contains(query))
    }
}

struct OutlineResult {
    entry_index: usize,
    source_only: bool,
}

fn search_entries(entries: &[OutlineEntry], query: &str) -> Vec<OutlineResult> {
    let query = query.trim().to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter_map(|(entry_index, entry)| {
            let label_match = entry.matches_label(&query);
            (label_match || entry.lowercase_source.contains(&query)).then_some(OutlineResult {
                entry_index,
                source_only: !label_match,
            })
        })
        .collect()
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
        // Index what the source editor displays, not the generated document.
        lowercase_source: document
            .section_source(None)
            .unwrap_or_default()
            .to_lowercase(),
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
                lowercase_source: document
                    .section_source(Some(block.id))
                    .unwrap_or_default()
                    .to_lowercase(),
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
    matches: Vec<OutlineResult>,
    selected: Option<IndexPath>,
    _workspace_updates: Subscription,
}

impl OutlineSearch {
    fn is_current(&self, cx: &App) -> bool {
        self.workspace
            .upgrade()
            .is_some_and(|view| self.target.is_current(view.read(cx)))
    }

    fn result(&self, index: IndexPath) -> Option<(&OutlineEntry, &OutlineResult)> {
        let result = self.matches.get(index.row)?;
        Some((&self.entries[result.entry_index], result))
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
        self.matches = search_entries(&self.entries, query);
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
        let (entry, result) = self.result(index)?;
        let selector = entry.section.map_or_else(
            || "outline-search-root".into(),
            |id| format!("outline-search-result-{id}"),
        );
        let label = match &entry.filename {
            Some(filename) => format!("{} · {filename}", entry.title),
            None => entry.title.clone(),
        };
        let kind = entry.kind.label();
        let detail = if result.source_only {
            format!("{kind} · Source match")
        } else {
            kind.into()
        };
        Some(
            ListItem::new(selector.clone())
                .debug_selector(move || selector)
                .accessibility_label(format!("{label}, {detail}"))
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
                        .child(detail),
                ),
        )
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl gpui_kit::IntoElement {
        let (selector, message) = if self.is_current(cx) {
            ("outline-search-empty", "No matches in this document.")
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
        let Some((entry, _)) = self.selected.and_then(|index| self.result(index)) else {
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
            "Search titles, source, and the main .tex filename in this document."
        } else {
            "Search titles and source in this document."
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
                    matches: search_entries(&entries, ""),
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
                .title("Search document")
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
                                .child(List::new(&list).search_placeholder("Search document…")),
                        ),
                )
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Bounds, Modifiers, TestAppContext, VisualTestContext, WindowBounds, WindowOptions};

    use super::*;
    use crate::{
        document::Block,
        workspace::{InstalledCatalog, Projects},
    };

    fn hits(entries: &[OutlineEntry], query: &str) -> Vec<(Option<Uuid>, bool)> {
        search_entries(entries, query)
            .into_iter()
            .map(|result| (entries[result.entry_index].section, result.source_only))
            .collect()
    }

    #[test]
    fn searches_titles_and_immediate_source_in_document_order() {
        use BlockKind::*;

        let mut document = Document::new();
        document.title = "Writing Notes".into();
        document.preamble = "% preambleonly".into();
        document.blocks = [
            (RawLatex, "needle in front matter"),
            (Heading, " Première Étude "),
            (RawLatex, "parent body"),
            (Subheading, "   "),
            (Paragraph, "Café & tea"),
            (Subsubheading, "Detailed Results"),
            (RawLatex, "needle in deepest scope\nneedle again"),
            (Heading, "Appendix"),
            (RawLatex, "sibling body"),
        ]
        .map(|(kind, text)| Block {
            text: text.into(),
            ..Block::new(kind)
        })
        .into();
        let [parent, child, deepest, sibling] = [1, 3, 5, 7].map(|i| Some(document.blocks[i].id));
        let entries = outline_entries(&document, None);

        for (query, expected) in [
            ("NOTES", vec![(None, false)]),
            (" ÉTUDE ", vec![(parent, false)]),
            ("untitled subsection", vec![(child, false)]),
            ("detailed", vec![(deepest, false)]),
            ("parent body", vec![(parent, true)]),
            (r"CAFÉ \& TEA", vec![(child, true)]),
            ("deepest scope", vec![(deepest, true)]),
            ("sibling body", vec![(sibling, true)]),
            ("needle", vec![(None, true), (deepest, true)]),
            ("preambleonly", vec![]),
            (r"\documentclass", vec![]),
            (
                "  ",
                vec![
                    (None, false),
                    (parent, false),
                    (child, false),
                    (deepest, false),
                    (sibling, false),
                ],
            ),
        ] {
            assert_eq!(hits(&entries, query), expected, "{query:?}");
        }
    }

    #[test]
    fn imported_filename_and_displayed_source_are_searchable() {
        let input = tempfile::tempdir().unwrap();
        std::fs::write(
            input.path().join("Fieldwork.tex"),
            r"\documentclass{article}\begin{document}Front text\section{Methods}Imported body\end{document}",
        )
        .unwrap();
        std::fs::write(input.path().join("unused.tex"), "not displayed").unwrap();
        let mut document = crate::latex_project::import(input.path()).unwrap();
        document.title = "Study notes".into();
        let entries = outline_entries(&document, None);
        let section = entries[1].section;
        assert!(section.is_some());
        assert_eq!(hits(&entries, "FIELDWORK.TEX"), [(None, false)]);
        assert_eq!(hits(&entries, "front text"), [(None, true)]);
        assert_eq!(hits(&entries, "imported body"), [(section, true)]);
        assert!(hits(&entries, "not displayed").is_empty());
        assert!(hits(&entries, r"\end{document}").is_empty());

        document.title.clear();
        let entries = outline_entries(&document, None);
        assert_eq!(entries[0].title, "Fieldwork.tex");
        assert_eq!(hits(&entries, "fieldwork.tex"), [(None, false)]);
    }

    #[gpui::test]
    fn body_results_open_the_keyboard_selection_and_focus_source(app: &mut TestAppContext) {
        let data = tempfile::tempdir().unwrap();
        app.background_executor.allow_parking();
        let (window, workspace) = app.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(0.), px(0.)),
                        gpui::size(px(1200.), px(760.)),
                    ))),
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| {
                    cx.new(|cx| {
                        Workspace::build(
                            Projects::in_directory(data.path().into()),
                            InstalledCatalog::default(),
                            Screen::Editing,
                            window,
                            cx,
                        )
                    })
                },
            )
            .unwrap()
        });
        let mut cx = VisualTestContext::from_window(window, app);
        cx.run_until_parked();
        let nested = cx.update(|window, cx| {
            workspace.update(cx, |view, cx| {
                let mut document = Document::new();
                document.blocks = [
                    (BlockKind::RawLatex, "Unique phrase in front matter"),
                    (BlockKind::Heading, "Methods"),
                    (BlockKind::Subheading, "Results"),
                    (BlockKind::RawLatex, "Unique phrase in subsection body"),
                ]
                .map(|(kind, text)| Block {
                    text: text.into(),
                    ..Block::new(kind)
                })
                .into();
                let nested = document.blocks[2].id;
                view.replace_document(document, window, cx);
                window.activate_window();
                nested
            })
        });
        for selector in ["assets-tab", "search-outline"] {
            let target = cx.debug_bounds(selector).unwrap();
            cx.simulate_click(target.center(), Modifiers::default());
        }
        cx.simulate_input("UNIQUE PHRASE");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert!(cx.debug_bounds("outline-search-root").is_some());
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();

        assert!(cx.debug_bounds("outline-search").is_none());
        assert!(cx.debug_bounds("section-source").is_some());
        cx.update(|window, cx| {
            let view = workspace.read(cx);
            assert_eq!(view.selected_section(), Some(nested));
            let source = view.source_editor().read(cx);
            assert_eq!(source.value(), "Unique phrase in subsection body");
            assert!(source.focus_handle(cx).is_focused(window));
        });
    }
}
