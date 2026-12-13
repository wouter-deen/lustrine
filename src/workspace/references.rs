use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, HashSet},
    fs::File,
    future::Future,
    io::Read as _,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Div, Entity, EntityId, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    ScrollStrategy, Styled as _, Subscription, UniformListScrollHandle, WeakEntity, Window,
    component::{
        ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogEntrance,
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::{ScrollableElement as _, ScrollbarAxis},
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};

use crate::{
    bibtex::{self, Entry},
    doi, export,
    latex_project::{BibliographyStyle, Bundle, MANAGED_BIBTEX, MAX_BIBTEX_BYTES},
    reference_library,
};

use super::{
    Workspace,
    citation_picker::{CitationChoice, valid_citation_key},
    reference_forms::{open_doi_reference, open_manual_reference},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Document,
    Library,
}

#[derive(Clone)]
struct Target {
    generation: EntityId,
    scope: Scope,
    file: String,
}

struct Catalog {
    source: Rc<str>,
    entries: Result<Vec<Entry>, String>,
}

impl Catalog {
    fn new(source: &str) -> Self {
        Self {
            source: source.into(),
            entries: bibtex::parse(source),
        }
    }
}

pub(super) struct References {
    search: Entity<InputState>,
    _events: Subscription,
    scroll: UniformListScrollHandle,
    scope: Scope,
    kind: Option<String>,
    snapshot: Option<Arc<Bundle>>,
    files: BTreeMap<String, Result<Rc<Catalog>, String>>,
    file: String,
    library: Option<Rc<Catalog>>,
    busy: bool,
    status: Option<String>,
}

impl References {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search references…"));
        let events = cx.subscribe_in(&search, window, |view, input, event, _, cx| {
            if &view.references.search == input && matches!(event, InputEvent::Change) {
                view.references
                    .scroll
                    .scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
        });
        Self {
            search,
            _events: events,
            scroll: UniformListScrollHandle::new(),
            scope: Scope::Document,
            kind: None,
            snapshot: None,
            files: BTreeMap::new(),
            file: MANAGED_BIBTEX.into(),
            library: None,
            busy: false,
            status: None,
        }
    }

    fn target(&self, scope: Scope) -> Target {
        Target {
            generation: self.search.entity_id(),
            scope,
            file: self.file.clone(),
        }
    }

    fn catalog(&self, target: &Target) -> Result<Option<&Rc<Catalog>>, String> {
        if target.generation != self.search.entity_id() {
            return Err("The project changed. Open References again to continue.".into());
        }
        match target.scope {
            Scope::Library => self.library.as_ref().map(Some).ok_or_else(|| {
                "The global library has not loaded. Choose Reload library to retry.".into()
            }),
            Scope::Document => self.files.get(&target.file).map_or(Ok(None), |catalog| {
                catalog.as_ref().map(Some).map_err(Clone::clone)
            }),
        }
    }

    fn source(&self, target: &Target) -> Result<Rc<str>, String> {
        Ok(self
            .catalog(target)?
            .map_or_else(|| Rc::from(""), |catalog| catalog.source.clone()))
    }
}

impl Workspace {
    pub(super) fn sync_references(&mut self) {
        let bundle = &self.history.document().latex_project;
        let state = &mut self.references;
        if Bundle::same_snapshot(&state.snapshot, bundle) {
            return;
        }
        state.files = bundle
            .iter()
            .flat_map(|bundle| bundle.bibtex_files())
            .map(|(path, bytes)| {
                let catalog = if bytes.len() > MAX_BIBTEX_BYTES {
                    Err("This file exceeds the 1 MiB reference editor limit.".into())
                } else {
                    std::str::from_utf8(bytes)
                        .map(|source| Rc::new(Catalog::new(source)))
                        .map_err(|_| "This bundled BibTeX file is not UTF-8.".into())
                };
                (path.into(), catalog)
            })
            .collect();
        if !state.files.contains_key(&state.file) {
            state.file = state
                .files
                .first_key_value()
                .map_or(MANAGED_BIBTEX, |(name, _)| name)
                .into();
        }
        state.snapshot = bundle.clone();
    }

    pub(super) fn citation_choices(&mut self) -> Vec<CitationChoice> {
        self.sync_references();
        let entries = || {
            self.references
                .files
                .values()
                .filter_map(|file| file.as_ref().ok()?.entries.as_ref().ok())
                .flatten()
        };
        let mut keys = HashSet::new();
        let mut ambiguous = HashSet::new();
        for entry in entries() {
            let key = entry.key.to_ascii_lowercase();
            if !keys.insert(key.clone()) {
                ambiguous.insert(key);
            }
        }
        entries()
            .filter(|entry| {
                valid_citation_key(&entry.key)
                    && !ambiguous.contains(&entry.key.to_ascii_lowercase())
            })
            .map(|entry| CitationChoice {
                key: entry.key.clone(),
                title: entry.title.clone(),
                author: entry.author.clone(),
                year: entry.year.clone(),
            })
            .collect()
    }

    fn select_reference_scope(
        &mut self,
        scope: Scope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.references.scope = scope;
        self.references.kind = None;
        self.references.status = None;
        self.references
            .scroll
            .scroll_to_item(0, ScrollStrategy::Top);
        if scope == Scope::Library && self.references.library.is_none() {
            self.load_reference_library(window, cx);
        }
        cx.notify();
    }

    fn wait_for_references<T: 'static>(
        &mut self,
        message: &'static str,
        task: impl Future<Output = Result<T, String>> + 'static,
        finish: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) -> Result<(), String>
        + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.references.search.entity_id();
        self.references.busy = true;
        self.references.status = Some(message.into());
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |view, window, cx| {
                if view.references.search.entity_id() != generation {
                    return;
                }
                view.references.busy = false;
                view.references.status = None;
                if let Err(error) = result.and_then(|value| finish(view, value, window, cx)) {
                    view.references.status = Some(error);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_reference_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.references.busy {
            return;
        }
        match self.projects.reference_directory() {
            Ok(root) => {
                let task = cx
                    .background_executor()
                    .spawn(async move { reference_library::load(&root) });
                self.wait_for_references(
                    "Loading global library…",
                    task,
                    |view, source, _, _| {
                        view.references.library = Some(Rc::new(Catalog::new(&source)));
                        Ok(())
                    },
                    window,
                    cx,
                );
            }
            Err(error) => self.references.status = Some(error),
        }
        cx.notify();
    }

    fn append_references(
        &mut self,
        target: &Target,
        added: &str,
        external: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.sync_references();
        let old = self.references.source(target)?;
        let source = merge_bibtex(&old, added)?;
        self.commit_references(target, &old, source, external, window, cx)
    }

    fn commit_references(
        &mut self,
        target: &Target,
        expected: &str,
        source: String,
        external: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.projects.edits_blocked() || self.references.busy {
            return Err("Wait for the current operation to finish.".into());
        }
        if self.references.source(target)?.as_ref() != expected {
            return Err("The bibliography changed. Reopen this entry before editing it.".into());
        }
        check_size(&source)?;
        if source == expected {
            return Ok(());
        }
        match target.scope {
            Scope::Document => {
                let bundle = Bundle::with_bibtex(
                    self.history.document().latex_project.as_deref(),
                    target.file.clone(),
                    source,
                )?;
                if self.edit(|doc| doc.latex_project = Some(bundle), cx) {
                    if external {
                        // Library and file imports may contain TeX. Do not feed new data to
                        // a running trusted session without another explicit trust decision.
                        self.stop_worker();
                        self.session += 1;
                        self.trust_pending = false;
                        self.trusted = false;
                    } else {
                        self.recheck_preview_bundle(window, cx);
                    }
                    self.references.status = Some(if external {
                        "Added to the document. Start live preview again to trust the new BibTeX."
                            .into()
                    } else {
                        "Document references updated. Save the project to keep changes.".into()
                    });
                    cx.notify();
                } else {
                    return Err(self
                        .projects
                        .notice
                        .clone()
                        .unwrap_or_else(|| "Could not update document references.".into()));
                }
            }
            Scope::Library => {
                let root = self.projects.reference_directory()?;
                let expected = expected.to_owned();
                let task = cx.background_executor().spawn(async move {
                    reference_library::replace(&root, &expected, &source)?;
                    Ok(source)
                });
                self.wait_for_references(
                    "Saving global library…",
                    task,
                    |view, source, _, _| {
                        view.references.library = Some(Rc::new(Catalog::new(&source)));
                        view.references.status =
                            Some("Global library saved on this device.".into());
                        Ok(())
                    },
                    window,
                    cx,
                );
            }
        }
        Ok(())
    }

    fn look_up_reference(
        &mut self,
        target: Target,
        doi: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let current = self.references.source(&target)?;
        if find_doi(&current, &doi)?.is_some() {
            return Err("This DOI is already present in the selected bibliography.".into());
        }
        let root = self.projects.reference_directory()?;
        let task = cx.background_executor().spawn(async move {
            if let Ok(source) = reference_library::load(&root)
                && let Ok(Some(cached)) = find_doi(&source, &doi)
            {
                return Ok((cached, true));
            }
            doi::lookup(&doi).map(|source| (source, false))
        });
        self.wait_for_references(
            "Looking up DOI metadata…",
            task,
            move |view, (source, cached), window, cx| {
                view.append_references(&target, &source, cached, window, cx)
            },
            window,
            cx,
        );
        Ok(())
    }

    fn import_bibtex(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import BibTeX File".into()),
        });
        let executor = cx.background_executor().clone();
        self.wait_for_references(
            "Importing BibTeX…",
            async move {
                let paths = picker
                    .await
                    .map_err(|_| "The BibTeX picker stopped responding.")?
                    .map_err(|error| error.to_string())?;
                match paths.and_then(|paths| paths.into_iter().next()) {
                    Some(path) => {
                        executor
                            .spawn(async move { read_bibtex(&path).map(Some) })
                            .await
                    }
                    None => Ok(None),
                }
            },
            move |view, source, window, cx| {
                if let Some(source) = source {
                    view.append_references(&target, &source, true, window, cx)?;
                }
                Ok(())
            },
            window,
            cx,
        );
    }

    fn export_bibtex(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let result = self
            .references
            .source(&target)
            .map(|source| source.to_string());
        let source = match result {
            Ok(source) => source,
            Err(error) => {
                self.references.status = Some(error);
                cx.notify();
                return;
            }
        };
        let name = if target.scope == Scope::Library {
            "Library.bib"
        } else {
            target.file.rsplit('/').next().unwrap_or(MANAGED_BIBTEX)
        };
        let directory = self
            .projects
            .path
            .as_deref()
            .and_then(Path::parent)
            .unwrap_or(Path::new("."));
        let picker = cx.prompt_for_new_path(directory, Some(name));
        let executor = cx.background_executor().clone();
        self.wait_for_references(
            "Exporting BibTeX…",
            async move {
                let path = picker
                    .await
                    .map_err(|_| "The BibTeX save dialog stopped responding.")?
                    .map_err(|error| error.to_string())?;
                let Some(path) = path else { return Ok(None) };
                let path = bibtex_destination(path);
                executor
                    .spawn(async move {
                        // Do not silently overwrite an external bibliography (including after suffix correction).
                        export::latex(&source, &path, false)?;
                        Ok(Some(path))
                    })
                    .await
            },
            |view, path, _, _| {
                if let Some(path) = path {
                    view.references.status = Some(format!("Exported to {}.", path.display()));
                }
                Ok(())
            },
            window,
            cx,
        );
    }

    fn set_bibliography_style(
        &mut self,
        style: BibliographyStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.edits_blocked() || self.references.busy {
            return;
        }
        let current = self.history.document().latex_project.as_deref();
        let result = match current {
            Some(bundle) => bundle.with_bibliography_style(style),
            None => Bundle::with_bibtex(None, MANAGED_BIBTEX.into(), String::new())
                .and_then(|bundle| bundle.with_bibliography_style(style)),
        };
        match result {
            Ok(bundle)
                if current.map_or_else(BibliographyStyle::default, Bundle::bibliography_style)
                    != style =>
            {
                if self.edit(|doc| doc.latex_project = Some(bundle), cx) {
                    self.recheck_preview_bundle(window, cx);
                }
            }
            Ok(_) => {}
            Err(error) => self.references.status = Some(error),
        }
        cx.notify();
    }

    pub(super) fn reference_manager(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.references;
        let scope = state.scope;
        let target = state.target(scope);
        let catalog = state.catalog(&target);
        let editable = !state.busy
            && !self.projects.edits_blocked()
            && catalog.is_ok()
            && catalog
                .as_ref()
                .ok()
                .and_then(|file| *file)
                .is_none_or(|file| file.entries.is_ok());
        let panel = div()
            .debug_selector(|| "reference-manager".into())
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child("References"),
            )
            .child(
                div().flex().gap_1().children(
                    [
                        (Scope::Document, "reference-document", "Document"),
                        (Scope::Library, "reference-library", "Library"),
                    ]
                    .map(|(item, id, label)| {
                        Button::new(id)
                            .debug_selector(move || id.into())
                            .xsmall()
                            .flex_1()
                            .outline()
                            .selected(item == scope)
                            .label(label)
                            .disabled(state.busy)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.select_reference_scope(item, window, cx)
                            }))
                    }),
                ),
            )
            .when(scope == Scope::Document && state.files.len() > 1, |panel| {
                panel.child(self.reference_files(cx))
            })
            .child(
                Input::new(&state.search)
                    .small()
                    .cleanable(true)
                    .aria_label("Search references"),
            )
            .child(self.reference_actions(target.clone(), editable, cx))
            .when(
                scope == Scope::Document && self.history.document().imported_latex().is_none(),
                |panel| panel.child(self.bibliography_style_menu(cx)),
            )
            .when_some(state.status.as_ref(), |panel, status| {
                panel.child(note(status.clone(), cx))
            });
        match catalog {
            Ok(None) => panel.child(note("Add a reference or import a BibTeX file. Document references travel with the project.", cx)),
            Ok(Some(catalog)) => match &catalog.entries {
                Ok(entries) if entries.is_empty() => panel.child(note("No references yet.", cx)),
                Ok(_) => panel.child(self.reference_list(target, catalog, editable, cx)),
                Err(error) => panel.child(note(error.clone(), cx)),
            },
            Err(error) => panel.when(!state.busy, |panel| panel.child(note(error, cx))),
        }
    }

    fn reference_actions(&self, target: Target, editable: bool, cx: &mut Context<Self>) -> Div {
        let weak = cx.entity().downgrade();
        let add_target = target.clone();
        let import_target = target.clone();
        let has_source = self
            .references
            .catalog(&target)
            .ok()
            .flatten()
            .is_some_and(|c| !c.source.trim().is_empty());
        let busy = self.references.busy || self.projects.edits_blocked();
        div()
            .flex()
            .gap_1()
            .items_center()
            .child(
                Button::new("add-reference")
                    .debug_selector(|| "add-reference".into())
                    .xsmall()
                    .primary()
                    .label("Add…")
                    .disabled(!editable)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        let target = add_target.clone();
                        open_manual_reference(window, cx, move |view, source, window, cx| {
                            view.append_references(&target, &source, false, window, cx)
                        });
                    })),
            )
            .child(
                Button::new("import-bibtex")
                    .debug_selector(|| "import-bibtex".into())
                    .xsmall()
                    .outline()
                    .label("Import…")
                    .disabled(!editable)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.import_bibtex(import_target.clone(), window, cx)
                    })),
            )
            .child(
                Button::new("reference-actions")
                    .xsmall()
                    .ghost()
                    .label("More")
                    .dropdown_caret(true)
                    .disabled(busy)
                    .dropdown_menu(move |menu, _, _| {
                        let doi_target = target.clone();
                        let export_target = target.clone();
                        let doi_view = weak.clone();
                        let export_view = weak.clone();
                        let reload_view = weak.clone();
                        let menu = menu
                            .item(
                                PopupMenuItem::new("Look up DOI…")
                                    .disabled(!editable)
                                    .on_click(move |_, window, cx| {
                                        let target = doi_target.clone();
                                        let _ = doi_view.update(cx, |_, cx| {
                                            open_doi_reference(
                                                window,
                                                cx,
                                                move |view, doi, window, cx| {
                                                    view.look_up_reference(
                                                        target.clone(),
                                                        doi,
                                                        window,
                                                        cx,
                                                    )
                                                },
                                            )
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new("Export BibTeX…")
                                    .disabled(!has_source)
                                    .on_click(move |_, window, cx| {
                                        let _ = export_view.update(cx, |view, cx| {
                                            view.export_bibtex(export_target.clone(), window, cx)
                                        });
                                    }),
                            );
                        if target.scope == Scope::Library {
                            menu.item(PopupMenuItem::new("Reload library").on_click(
                                move |_, window, cx| {
                                    let _ = reload_view.update(cx, |view, cx| {
                                        view.load_reference_library(window, cx)
                                    });
                                },
                            ))
                        } else {
                            menu
                        }
                    }),
            )
    }

    fn reference_files(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let current = self.references.file.clone();
        let files = self.references.files.keys().cloned().collect::<Vec<_>>();
        let weak = cx.entity().downgrade();
        Button::new("bibliography-file")
            .xsmall()
            .outline()
            .dropdown_caret(true)
            .label(super::short_label(&current))
            .tooltip(current.clone())
            .dropdown_menu(move |menu, _, _| {
                files.iter().cloned().fold(menu, |menu, file| {
                    let weak = weak.clone();
                    menu.item(
                        PopupMenuItem::new(file.clone())
                            .checked(file == current)
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |view, cx| {
                                    view.references.file = file.clone();
                                    view.references.kind = None;
                                    view.references.status = None;
                                    view.references
                                        .scroll
                                        .scroll_to_item(0, ScrollStrategy::Top);
                                    cx.notify();
                                });
                            }),
                    )
                })
            })
    }

    fn bibliography_style_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        const STYLES: [(BibliographyStyle, &str); 3] = [
            (BibliographyStyle::Numeric, "Numeric"),
            (BibliographyStyle::AuthorYear, "Author–year"),
            (BibliographyStyle::Alphabetic, "Alphabetic"),
        ];
        let style = self
            .history
            .document()
            .latex_project
            .as_deref()
            .map_or_else(BibliographyStyle::default, Bundle::bibliography_style);
        let label = STYLES
            .iter()
            .find(|(option, _)| *option == style)
            .map_or("Numeric", |(_, label)| label);
        let weak = cx.entity().downgrade();
        Button::new("citation-style")
            .debug_selector(|| "citation-style".into())
            .xsmall()
            .outline()
            .label(format!("Style: {label}"))
            .dropdown_caret(true)
            .disabled(self.references.busy || self.projects.edits_blocked())
            .dropdown_menu(move |menu, _, _| {
                STYLES.into_iter().fold(menu, |menu, (option, label)| {
                    let weak = weak.clone();
                    menu.item(PopupMenuItem::new(label).checked(option == style).on_click(
                        move |_, window, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                view.set_bibliography_style(option, window, cx)
                            });
                        },
                    ))
                })
            })
    }

    fn reference_list(
        &self,
        target: Target,
        catalog: &Rc<Catalog>,
        editable: bool,
        cx: &Context<Self>,
    ) -> Div {
        let entries = catalog.entries.as_deref().unwrap_or_default();
        let query = self
            .references
            .search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let kinds = entries
            .iter()
            .map(|entry| entry.kind.to_ascii_lowercase())
            .collect::<BTreeSet<_>>();
        let kind = self
            .references
            .kind
            .clone()
            .filter(|kind| kinds.contains(kind));
        let matches = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                kind.as_ref()
                    .is_none_or(|kind| entry.kind.eq_ignore_ascii_case(kind))
                    && (query.is_empty()
                        || [
                            &entry.key,
                            &entry.title,
                            &entry.author,
                            &entry.year,
                            &entry.doi,
                        ]
                        .into_iter()
                        .any(|field| field.to_lowercase().contains(&query)))
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        let weak = cx.entity().downgrade();
        let list = div().flex().flex_col().flex_1().min_h_0().gap_1().child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .gap_1()
                .child(note(format!("{} of {}", matches.len(), entries.len()), cx))
                .child(
                    Button::new("reference-type-filter")
                        .xsmall()
                        .ghost()
                        .dropdown_caret(true)
                        .label(kind.as_deref().unwrap_or("All types").to_owned())
                        .dropdown_menu(move |menu, _, _| {
                            std::iter::once(None)
                                .chain(kinds.iter().cloned().map(Some))
                                .fold(menu, |menu, item| {
                                    let weak = weak.clone();
                                    menu.item(
                                        PopupMenuItem::new(
                                            item.as_deref().unwrap_or("All types").to_owned(),
                                        )
                                        .checked(item == kind)
                                        .on_click(
                                            move |_, _, cx| {
                                                let _ = weak.update(cx, |view, cx| {
                                                    view.references.kind = item.clone();
                                                    view.references
                                                        .scroll
                                                        .scroll_to_item(0, ScrollStrategy::Top);
                                                    cx.notify();
                                                });
                                            },
                                        ),
                                    )
                                })
                        }),
                ),
        );
        if matches.is_empty() {
            return list.child(note("No matching references.", cx));
        }
        let weak = cx.entity().downgrade();
        let catalog = catalog.clone();
        list.child(
            div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(
                    uniform_list("reference-results", matches.len(), move |range, _, cx| {
                        let entries = catalog.entries.as_deref().unwrap_or_default();
                        matches[range]
                            .iter()
                            .map(|&index| {
                                reference_row(
                                    &entries[index],
                                    index,
                                    &target,
                                    &catalog,
                                    editable,
                                    &weak,
                                    cx,
                                )
                            })
                            .collect()
                    })
                    .size_full()
                    .track_scroll(&self.references.scroll),
                )
                .scrollbar(&self.references.scroll, ScrollbarAxis::Vertical),
        )
    }
}

fn reference_row(
    entry: &Entry,
    index: usize,
    target: &Target,
    catalog: &Rc<Catalog>,
    editable: bool,
    view: &WeakEntity<Workspace>,
    cx: &gpui_kit::App,
) -> Div {
    let title = if entry.title.is_empty() {
        &entry.key
    } else {
        &entry.title
    };
    let byline = [&entry.author, &entry.year, &entry.key]
        .into_iter()
        .filter(|field| !field.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" · ");
    let edit_target = target.clone();
    let view = view.clone();
    let expected = catalog.source.clone();
    let entry_range = entry.range.clone();
    let key = entry.key.clone();
    div().h(px(50.)).pr_2().flex().items_center().child(
        Button::new(("reference-entry", index))
            .debug_selector(move || format!("reference-entry-{index}"))
            .w_full()
            .h_full()
            .min_w_0()
            .ghost()
            .disabled(!editable)
            .accessibility_label(format!("Edit reference {}", entry.key))
            .tooltip(entry.key.clone())
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_left()
                    .child(div().text_sm().truncate().child(title.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(byline),
                    ),
            )
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |_, cx| {
                    open_entry_dialog(
                        edit_target.clone(),
                        expected.clone(),
                        entry_range.clone(),
                        key.clone(),
                        window,
                        cx,
                    )
                });
            }),
    )
}

struct EntryDialog {
    workspace: WeakEntity<Workspace>,
    target: Target,
    expected: Rc<str>,
    range: Range<usize>,
    editor: Entity<EditorState>,
    key: String,
    confirm_delete: bool,
    error: Option<String>,
}

impl EntryDialog {
    fn commit(&mut self, delete: bool, window: &mut Window, cx: &mut Context<Self>) {
        let result = (|| {
            let fragment = if delete {
                String::new()
            } else {
                self.editor.read(cx).text().to_string()
            };
            let updated = replace_entry(&self.expected, self.range.clone(), &fragment, delete)?;
            self.workspace
                .update(cx, |view, cx| {
                    view.sync_references();
                    view.commit_references(&self.target, &self.expected, updated, false, window, cx)
                })
                .map_err(|error| error.to_string())?
        })();
        match result {
            Ok(()) => window.close_dialog(cx),
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }
}

impl Render for EntryDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let key = self.key.clone();
        let can_attach = self.target.scope == Scope::Library;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(note(
                "Edit this entry as BibTeX. Comments and other entries in the file stay unchanged.",
                cx,
            ))
            .child(
                Editor::new(&self.editor)
                    .h(px(190.))
                    .w_full()
                    .aria_label("BibTeX entry"),
            )
            .when_some(self.error.as_ref(), |pane, error| {
                pane.child(note(error.clone(), cx))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("copy-citation-key")
                            .small()
                            .outline()
                            .label("Copy key")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(key.clone()))
                            }),
                    )
                    .when(can_attach, |row| {
                        row.child(
                            Button::new("attach-reference")
                                .debug_selector(|| "attach-reference".into())
                                .small()
                                .outline()
                                .label("Add to document")
                                .on_click(cx.listener(|dialog, _, window, cx| {
                                    let source = &dialog.expected[dialog.range.clone()];
                                    let result = dialog
                                        .workspace
                                        .update(cx, |view, cx| {
                                            view.sync_references();
                                            let target = view.references.target(Scope::Document);
                                            view.append_references(
                                                &target, source, true, window, cx,
                                            )
                                        })
                                        .map_err(|error| error.to_string())
                                        .and_then(|result| result);
                                    match result {
                                        Ok(()) => window.close_dialog(cx),
                                        Err(error) => {
                                            dialog.error = Some(error);
                                            cx.notify();
                                        }
                                    }
                                })),
                        )
                    })
                    .child(
                        Button::new("delete-reference")
                            .small()
                            .danger()
                            .label(if self.confirm_delete {
                                "Confirm delete"
                            } else {
                                "Delete…"
                            })
                            .on_click(cx.listener(|dialog, _, window, cx| {
                                if dialog.confirm_delete {
                                    dialog.commit(true, window, cx);
                                } else {
                                    dialog.confirm_delete = true;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("apply-reference")
                            .debug_selector(|| "apply-reference".into())
                            .small()
                            .primary()
                            .label("Apply")
                            .on_click(cx.listener(|dialog, _, window, cx| {
                                dialog.commit(false, window, cx)
                            })),
                    ),
            )
    }
}

fn open_entry_dialog(
    target: Target,
    source: Rc<str>,
    range: Range<usize>,
    key: String,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let workspace = cx.entity().downgrade();
    let value = source[range.clone()].to_owned();
    let title = format!("Reference: {}", super::short_label(&key));
    let editor = cx.new(|cx| {
        EditorState::new(window, cx)
            .line_number(true)
            .default_value(value)
    });
    let dialog = cx.new(|_| EntryDialog {
        workspace,
        target,
        expected: source,
        range,
        editor: editor.clone(),
        key,
        error: None,
        confirm_delete: false,
    });
    let focus = Cell::new(true);
    window.open_dialog(cx, move |surface, window, cx| {
        if focus.replace(false) {
            editor.focus_handle(cx).focus(window, cx);
        }
        surface
            .centered()
            .width(px(580.))
            .entrance(DialogEntrance::None)
            .title(title.clone())
            .child(dialog.clone())
    });
}

fn note(text: impl Into<gpui_kit::SharedString>, cx: &gpui_kit::App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn check_size(source: &str) -> Result<(), String> {
    if source.len() > MAX_BIBTEX_BYTES {
        Err("The bibliography would exceed the 1 MiB reference editor limit.".into())
    } else if source.contains('\0') {
        Err("BibTeX source cannot contain NUL bytes.".into())
    } else {
        Ok(())
    }
}

fn read_bibtex(path: &Path) -> Result<String, String> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("bib"))
    {
        return Err("Choose a .bib file.".into());
    }
    if !path.is_file() {
        return Err("Choose a readable BibTeX file.".into());
    }
    let mut buffer = Vec::new();
    File::open(path)
        .and_then(|file| {
            file.take((MAX_BIBTEX_BYTES + 1) as u64)
                .read_to_end(&mut buffer)
        })
        .map_err(|error| format!("Could not read the BibTeX file: {error}"))?;
    let source = String::from_utf8(buffer).map_err(|_| "The BibTeX file is not UTF-8.")?;
    check_size(&source)?;
    Ok(source)
}

fn bibtex_destination(mut path: PathBuf) -> PathBuf {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("bib"))
    {
        path.set_extension("bib");
    }
    path
}

fn find_doi(source: &str, doi: &str) -> Result<Option<String>, String> {
    Ok(bibtex::parse(source)?
        .into_iter()
        .find(|entry| doi::normalize(&entry.doi).is_ok_and(|value| value == doi))
        .map(|entry| source[entry.range].to_owned()))
}

fn check_duplicates<'a>(
    existing: impl IntoIterator<Item = &'a Entry>,
    added: &'a [Entry],
) -> Result<(), String> {
    let mut keys = HashSet::new();
    let mut dois = HashSet::new();
    for entry in existing {
        keys.insert(entry.key.to_ascii_lowercase());
        if let Ok(doi) = doi::normalize(&entry.doi) {
            dois.insert(doi);
        }
    }
    for entry in added {
        if !keys.insert(entry.key.to_ascii_lowercase()) {
            return Err(format!(
                "Duplicate citation key: {}. No references were changed.",
                entry.key
            ));
        }
        if let Ok(doi) = doi::normalize(&entry.doi)
            && !dois.insert(doi.clone())
        {
            return Err(format!("Duplicate DOI: {doi}. No references were changed."));
        }
    }
    Ok(())
}

fn merge_bibtex(current: &str, added: &str) -> Result<String, String> {
    check_size(added)?;
    let entries = bibtex::parse(current)?;
    let incoming = bibtex::parse(added)?;
    if incoming.is_empty() {
        return Err("No BibTeX entries were found.".into());
    }
    check_duplicates(&entries, &incoming)?;
    let updated = if current.is_empty() {
        added.to_owned()
    } else {
        format!("{current}\n\n{added}")
    };
    check_size(&updated)?;
    Ok(updated)
}

fn replace_entry(
    current: &str,
    range: Range<usize>,
    edited: &str,
    delete: bool,
) -> Result<String, String> {
    let entries = bibtex::parse(current)?;
    if !entries.iter().any(|entry| entry.range == range) {
        return Err("This entry is no longer available.".into());
    }
    let edited = edited.trim();
    check_size(edited)?;
    if !delete {
        let incoming = bibtex::parse(edited)?;
        if incoming.len() != 1 || incoming[0].range != (0..edited.len()) {
            return Err("Enter exactly one BibTeX entry, without extra text or directives.".into());
        }
        check_duplicates(
            entries.iter().filter(|entry| entry.range != range),
            &incoming,
        )?;
    }
    let mut updated = current.to_owned();
    updated.replace_range(range, edited);
    check_size(&updated)?;
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_keys_and_normalized_dois_are_detected_before_merge() {
        let original = "@article{Key, doi={10.1234/Example}}\n";
        assert!(
            merge_bibtex(original, "@book{key}")
                .unwrap_err()
                .contains("key")
        );
        assert!(
            merge_bibtex(
                original,
                "@book{other, doi={https://doi.org/10.1234/example}}"
            )
            .unwrap_err()
            .contains("DOI")
        );
        assert!(merge_bibtex("", "@book{x}\n@article{X}").is_err());
        assert_eq!(
            find_doi(original, "10.1234/example").unwrap().unwrap(),
            original.trim()
        );
    }

    #[test]
    fn entry_replacement_preserves_every_other_byte() {
        let source =
            "% comment\r\n@string{s = {Journal}}\r\n@article{a, journal=s}\r\n@book{b}\r\n";
        let range = bibtex::parse(source).unwrap().remove(0).range;
        assert!(replace_entry(source, range.clone(), "@book{b}", false).is_err());
        assert!(replace_entry(source, range.clone(), "@book{x}\n@book{y}", false).is_err());
        assert_eq!(
            replace_entry(source, range.clone(), "@book{x}", false).unwrap(),
            source.replace("@article{a, journal=s}", "@book{x}")
        );
        assert_eq!(
            replace_entry(source, range, "", true).unwrap(),
            source.replace("@article{a, journal=s}", "")
        );
    }
}
