use std::{cell::Cell, collections::BTreeSet};

use gpui_kit::{
    App, AppContext as _, Context, Div, Entity, Focusable as _, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, PromptLevel, Render, ScrollStrategy,
    Stateful, Styled as _, Subscription, UniformListScrollHandle, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        dialog::{DialogEntrance, DialogFooter},
        input::{Input, InputEvent, InputState},
        label::Label,
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::{ScrollableElement as _, ScrollbarAxis},
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};

use super::{
    Workspace,
    package_backend::{self, RepositoryCatalog, StorePackage},
    sidebar::WorkspacePage,
};
use crate::{
    document::{Document, PackageSource},
    package_options::{OptionKind, PackageOption, options_for, valid_package_name},
};

const PAGE_SIZE: usize = 20;

enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> From<Result<T, String>> for Load<T> {
    fn from(result: Result<T, String>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(error) => Self::Failed(error),
        }
    }
}

enum Install {
    Idle,
    Confirming(String),
    Running(String),
    Finished(String, Result<(), String>),
}

impl Install {
    fn busy(&self) -> bool {
        matches!(self, Self::Confirming(_) | Self::Running(_))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PackageView {
    Enabled,
    Browse,
}

#[derive(Clone, Copy)]
enum List {
    Enabled,
    Installed,
    Repository,
}

struct Search {
    input: Entity<InputState>,
    _events: Subscription,
}

impl Search {
    fn new(list: List, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let prompt = list.search_label();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(prompt));
        let events = cx.subscribe(&input, move |view, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                match list {
                    List::Installed => view
                        .packages
                        .installed_scroll
                        .scroll_to_item_strict(0, ScrollStrategy::Top),
                    List::Repository => view.packages.repository_page = 0,
                    List::Enabled => (),
                }
                cx.notify();
            }
            if matches!(list, List::Repository)
                && !input.read(cx).value().trim().is_empty()
                && (matches!(event, InputEvent::PressEnter { .. })
                    || (matches!(event, InputEvent::Change)
                        && matches!(view.packages.repository, Load::Idle)))
            {
                view.load_package_repository(cx);
            }
        });
        Self {
            input,
            _events: events,
        }
    }
}

impl List {
    fn search_label(self) -> &'static str {
        match self {
            Self::Enabled => "Enabled packages",
            Self::Installed => "Search installed packages",
            Self::Repository => "Search TeX Live",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Enabled => "enabled-package-list",
            Self::Installed => "installed-package-list",
            Self::Repository => "repository-package-list",
        }
    }
}

pub(super) struct Packages {
    installed: Load<BTreeSet<String>>,
    repository: Load<RepositoryCatalog>,
    load_repository: fn() -> Result<RepositoryCatalog, String>,
    installer_available: Option<bool>,
    install: Install,
    view: PackageView,
    enabled_page: usize,
    installed_search: Search,
    installed_scroll: UniformListScrollHandle,
    repository_search: Search,
    repository_page: usize,
    document_generation: u64,
}

impl Packages {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        Self {
            installed: Load::Idle,
            repository: Load::Idle,
            load_repository: package_backend::catalog,
            installer_available: None,
            install: Install::Idle,
            view: PackageView::Enabled,
            enabled_page: 0,
            installed_search: Search::new(List::Installed, window, cx),
            installed_scroll: UniformListScrollHandle::new(),
            repository_search: Search::new(List::Repository, window, cx),
            repository_page: 0,
            document_generation: 0,
        }
    }

    fn is_installed(&self, name: &str) -> Option<bool> {
        match &self.installed {
            Load::Ready(names) => Some(names.contains(name)),
            _ => None,
        }
    }

    fn installer_ready(&self) -> bool {
        !self.install.busy()
            && !matches!(self.installed, Load::Loading)
            && self.installer_available == Some(true)
    }

    fn can_install(&self, name: &str) -> bool {
        self.installer_ready()
            && matches!(&self.repository, Load::Ready(catalog) if catalog.packages.iter().any(|entry| entry.name == name && !entry.installed))
    }
}

#[derive(Clone)]
struct PackageTarget {
    document_generation: u64,
    name: String,
}

struct InstalledPackagesDialog {
    workspace: WeakEntity<Workspace>,
    _workspace_changes: Subscription,
}

impl Render for InstalledPackagesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().children(self.workspace.upgrade().map(|workspace| {
            workspace
                .read(cx)
                .installed_package_picker(&self.workspace, window, cx)
        }))
    }
}

struct PackageOptionsDialog {
    workspace: WeakEntity<Workspace>,
    target: PackageTarget,
    _document_changes: Subscription,
}

impl PackageOptionsDialog {
    fn set_option(&self, key: &'static str, value: Option<&str>, cx: &mut App) {
        let _ = self.workspace.update(cx, |view, cx| {
            view.set_package_option(&self.target, key, value, cx);
        });
    }
}

impl Render for PackageOptionsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.workspace.upgrade().and_then(|workspace| {
            let view = workspace.read(cx);
            let document = view.history.document();
            if view.packages.document_generation != self.target.document_generation
                || document.package_source(&self.target.name).is_some()
            {
                return None;
            }
            Some((
                document.packages.get(&self.target.name)?.clone(),
                view.projects.edits_blocked(),
            ))
        });
        let body = div()
            .id("package-options-dialog")
            .debug_selector(|| "package-options-dialog".into())
            .flex()
            .flex_col()
            .gap_3()
            .max_h(window.viewport_size().height * 0.62)
            .overflow_y_scrollbar();
        let Some((settings, busy)) = settings else {
            return body.child(Label::new(
                "This package is no longer configurable in the active document.",
            ));
        };
        body.child(small_label(
            "Changes apply immediately to this document.",
            cx,
        ))
        .children(options_for(&self.target.name).iter().map(|option| {
            let value = settings.get(option.key).map(String::as_str);
            package_option_row(&self.target.name, option, value, busy, cx)
        }))
    }
}

impl Workspace {
    fn package_target(&self, name: &str) -> PackageTarget {
        PackageTarget {
            document_generation: self.packages.document_generation,
            name: name.to_owned(),
        }
    }

    fn open_package_options(
        &mut self,
        target: &PackageTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let document = self.history.document();
        if self.projects.edits_blocked()
            || self.packages.document_generation != target.document_generation
            || document.imported_latex().is_some()
            || !document.packages.contains_key(&target.name)
            || document.package_source(&target.name).is_some()
            || options_for(&target.name).is_empty()
        {
            return;
        }
        let title = format!("{} options", package_display_name(&target.name));
        let workspace = cx.entity();
        let dialog = cx.new(|cx| PackageOptionsDialog {
            workspace: workspace.downgrade(),
            target: target.clone(),
            _document_changes: cx.observe(&workspace, |_, _, cx| cx.notify()),
        });
        window.open_dialog(cx, move |surface, _, _| {
            surface
                .centered()
                .entrance(DialogEntrance::None)
                .title(title.clone())
                .child(dialog.clone())
                .footer(
                    DialogFooter::new().child(
                        Button::new("done-package-options")
                            .debug_selector(|| "done-package-options".into())
                            .label("Done")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
        });
    }

    fn open_installed_packages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.packages.installed_scroll = UniformListScrollHandle::new();
        self.ensure_package_scan(cx);
        let workspace = cx.entity();
        let dialog = cx.new(|cx| InstalledPackagesDialog {
            workspace: workspace.downgrade(),
            _workspace_changes: cx.observe(&workspace, |_, _, cx| cx.notify()),
        });
        let search = self.packages.installed_search.input.clone();
        let initial_focus = Cell::new(true);
        window.open_dialog(cx, move |surface, window, cx| {
            if initial_focus.replace(false) {
                search.focus_handle(cx).focus(window, cx);
            }
            surface
                .centered()
                .entrance(DialogEntrance::None)
                .title("Installed packages")
                .child(dialog.clone())
                .footer(
                    DialogFooter::new().child(
                        Button::new("done-installed-packages")
                            .debug_selector(|| "done-installed-packages".into())
                            .label("Done")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
        });
    }

    pub(super) fn package_document_replaced(&mut self, cx: &mut Context<Self>) {
        self.packages.document_generation += 1;
        self.packages.enabled_page = 0;
        if !self.history.document().packages.is_empty() {
            self.ensure_package_scan(cx);
        }
    }

    pub(super) fn package_warning(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let document = self.history.document();
        if document.packages.is_empty() {
            return None;
        }
        let message = match &self.packages.installed {
            Load::Ready(installed) => {
                let mut missing = document
                    .packages
                    .keys()
                    .filter(|name| !installed.contains(*name));
                let sample = missing
                    .by_ref()
                    .take(3)
                    .map(|name| package_display_name(name))
                    .collect::<Vec<_>>();
                if sample.is_empty() {
                    return None;
                }
                let more = missing.count();
                let suffix = if more == 0 {
                    String::new()
                } else {
                    format!(" and {more} more")
                };
                format!("Missing TeX packages: {}{suffix}", sample.join(", "))
            }
            Load::Failed(_) => "Could not check this document’s TeX packages.".into(),
            Load::Idle | Load::Loading => return None,
        };
        Some(
            div()
                .debug_selector(|| "package-warning".into())
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .border_t_1()
                .border_color(cx.theme().sidebar_border)
                .child(Label::new(message).text_sm())
                .child(
                    Button::new("review-document-packages")
                        .debug_selector(|| "review-document-packages".into())
                        .label("Review packages")
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.active_page = WorkspacePage::Packages;
                            view.packages.view = PackageView::Enabled;
                            cx.notify();
                        })),
                ),
        )
    }

    pub(super) fn ensure_package_scan(&mut self, cx: &mut Context<Self>) {
        if matches!(self.packages.installed, Load::Idle) {
            self.refresh_installed_packages(cx);
        }
    }

    fn refresh_installed_packages(&mut self, cx: &mut Context<Self>) {
        if matches!(self.packages.installed, Load::Loading)
            || matches!(self.packages.install, Install::Running(_))
        {
            return;
        }
        self.packages.installed = Load::Loading;
        cx.notify();
        let work = cx.background_spawn(async {
            (
                package_backend::installed(),
                package_backend::installer_available(),
            )
        });
        cx.spawn(async move |view, cx| {
            let (installed, installer_available) = work.await;
            let _ = view.update(cx, |view, cx| {
                view.packages.installed = installed.into();
                view.packages.installer_available = Some(installer_available);
                cx.notify();
            });
        })
        .detach();
    }

    fn load_package_repository(&mut self, cx: &mut Context<Self>) {
        if self.packages.install.busy() || matches!(self.packages.repository, Load::Loading) {
            return;
        }
        self.packages.repository = Load::Loading;
        self.packages.install = Install::Idle;
        self.packages.repository_page = 0;
        cx.notify();
        let load = self.packages.load_repository;
        let work = cx.background_spawn(async move { load() });
        cx.spawn(async move |view, cx| {
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                view.packages.repository = result.into();
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_package_install(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.packages.can_install(name) {
            return;
        }
        self.packages.install = Install::Confirming(name.to_owned());
        cx.notify();
        let repository = match &self.packages.repository {
            Load::Ready(catalog) => catalog
                .source
                .archive_year()
                .map(|year| format!("the TeX Live {year} archive")),
            _ => None,
        };
        let message = format!(
            "The package manager may install dependencies from {}. This does not change your document.",
            repository
                .as_deref()
                .unwrap_or("your configured repository"),
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Install {name} with TeX Live?"),
            Some(&message),
            &["Install Package", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            let confirmed = answer.await == Ok(0);
            let _ = view.update_in(cx, |view, _, cx| {
                if let Install::Confirming(name) =
                    std::mem::replace(&mut view.packages.install, Install::Idle)
                    && confirmed
                    && view.packages.can_install(&name)
                {
                    view.install_package(name, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_package(&mut self, name: String, cx: &mut Context<Self>) {
        let Load::Ready(catalog) = &self.packages.repository else {
            return;
        };
        let source = catalog.source.clone();
        self.packages.install = Install::Running(name.clone());
        let work = cx.background_spawn(async move {
            let result = package_backend::install(&name, &source);
            // Refresh even on failure: tlmgr may have made partial changes.
            (
                name,
                result,
                package_backend::installed(),
                package_backend::installer_available(),
            )
        });
        cx.spawn(async move |view, cx| {
            let (name, result, installed, installer_available) = work.await;
            let _ = view.update(cx, |view, cx| {
                if result.is_ok()
                    && let Load::Ready(catalog) = &mut view.packages.repository
                    && let Some(entry) =
                        catalog.packages.iter_mut().find(|entry| entry.name == name)
                {
                    entry.installed = true;
                }
                view.packages.install = Install::Finished(name, result);
                view.packages.installed = installed.into();
                view.packages.installer_available = Some(installer_available);
                cx.notify();
            });
        })
        .detach();
    }

    fn set_package_enabled(
        &mut self,
        target: &PackageTarget,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let document = self.history.document();
        if self.projects.edits_blocked()
            || self.packages.document_generation != target.document_generation
            || document.imported_latex().is_some()
            || document.packages.contains_key(&target.name) == enabled
            || (!enabled && Document::DEFAULT_PACKAGES.contains(&target.name.as_str()))
            || (enabled
                && (!valid_package_name(&target.name)
                    || self.packages.is_installed(&target.name) != Some(true)
                    || document.package_source(&target.name).is_some()))
        {
            return;
        }
        self.edit(
            |document| {
                if enabled {
                    document
                        .packages
                        .insert(target.name.clone(), Default::default());
                } else {
                    document.packages.remove(&target.name);
                }
            },
            cx,
        );
    }

    fn set_package_option(
        &mut self,
        target: &PackageTarget,
        key: &'static str,
        value: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let document = self.history.document();
        if self.projects.edits_blocked()
            || self.packages.document_generation != target.document_generation
            || document.imported_latex().is_some()
            || !valid_package_name(&target.name)
            || document.package_source(&target.name).is_some()
        {
            return;
        }
        let Some(current) = document.packages.get(&target.name) else {
            return;
        };
        if current.get(key).map(String::as_str) == value
            || !options_for(&target.name)
                .iter()
                .any(|option| option.key == key && value.is_none_or(|value| option.accepts(value)))
        {
            return;
        }
        self.edit(
            |document| {
                if let Some(options) = document.packages.get_mut(&target.name) {
                    if let Some(value) = value {
                        options.insert(key.into(), value.into());
                    } else {
                        options.remove(key);
                    }
                }
            },
            cx,
        );
    }

    pub(super) fn packages_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let active = self.packages.view;
        let (id, content) = match active {
            PackageView::Enabled => (
                "packages-enabled-view",
                self.enabled_packages(cx).into_any_element(),
            ),
            PackageView::Browse => (
                "packages-browse-view",
                self.browse_packages(cx).into_any_element(),
            ),
        };
        div()
            .id("packages-panel")
            .debug_selector(|| "packages-panel".into())
            .w_full()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .self_start()
                    .flex_shrink_0()
                    .flex()
                    .gap_1()
                    .p_1()
                    .rounded_lg()
                    .bg(cx.theme().muted)
                    .children(
                        [
                            (
                                PackageView::Enabled,
                                "packages-enabled-tab",
                                "Enabled",
                                "Document packages",
                            ),
                            (
                                PackageView::Browse,
                                "packages-browse-tab",
                                "Browse",
                                "TeX Live catalog",
                            ),
                        ]
                        .map(|(tab, id, label, description)| {
                            let selected = active == tab;
                            Button::new(id)
                                .debug_selector(move || id.into())
                                .ghost()
                                .px_4()
                                .selected(selected)
                                .when(selected, |button| button.bg(cx.theme().list_active))
                                .toggled(selected)
                                .label(label)
                                .tooltip(description)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.packages.view = tab;
                                    cx.notify();
                                }))
                        }),
                    ),
            )
            .child(
                div()
                    .debug_selector(move || id.into())
                    .id(id)
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .pb_2()
                    .overflow_y_scrollbar()
                    .child(content),
            )
    }

    fn enabled_packages(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let document = self.history.document();
        let imported = document.imported_latex().is_some();
        let panel = package_view_body().child(
            package_toolbar()
                .child(
                    package_heading(
                        "Document packages",
                        if imported {
                            "View the packages available in your TeX installation."
                        } else if document.packages.is_empty() {
                            "No packages have been added to this document. Use Manage installed to enable one."
                        } else {
                            "Uncheck an added package to disable it. Default packages stay enabled."
                        },
                        cx,
                    )
                    .flex_basis(px(240.))
                    .flex_grow_1(),
                )
                .child(
                    Button::new("manage-installed-packages")
                        .debug_selector(|| "manage-installed-packages".into())
                        .outline()
                        .label("Manage installed…")
                        .accessibility_label("Manage installed packages")
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.open_installed_packages(window, cx)
                        })),
                ),
        );
        if imported {
            return panel.child(package_message(
                "Packages are managed in LaTeX",
                "To enable or configure a package, edit the imported project's LaTeX source.",
                cx,
            ));
        }
        let sources = document.package_sources();
        // Geometry is always loaded for page layout, not stored as a managed choice.
        let names = std::iter::once("geometry")
            .filter(|name| !document.packages.contains_key(*name))
            .chain(document.packages.keys().map(String::as_str));
        let page = page(names, self.packages.enabled_page);
        let workspace = cx.entity().downgrade();
        panel.child(
            package_view_body()
                .id(List::Enabled.id())
                .children(pager(List::Enabled, &page, &workspace, cx, |packages| {
                    &mut packages.enabled_page
                }))
                .child(package_list(
                    cx.theme().border,
                    page.items.into_iter().map(|name| {
                        self.local_package_row(
                            List::Enabled,
                            name,
                            sources.get(name),
                            &workspace,
                            cx,
                        )
                    }),
                )),
        )
    }

    fn installed_package_picker(
        &self,
        workspace: &WeakEntity<Workspace>,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let refresh = workspace.clone();
        let panel = div()
            .id("installed-package-picker")
            .debug_selector(|| "installed-package-picker".into())
            .flex()
            .flex_col()
            .gap_2()
            .child(small_label(
                if self.history.document().imported_latex().is_some() {
                    "Enable or configure packages in the imported LaTeX source."
                } else {
                    "Check a package to enable it for this document. Changes apply immediately."
                },
                cx,
            ))
            .child(
                div()
                    .debug_selector(|| "installed-package-search".into())
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().min_w_0().flex_1().child(search_input(
                        List::Installed,
                        &self.packages.installed_search,
                    )))
                    .child(
                        Button::new("refresh-local-packages")
                            .ghost()
                            .label("Refresh")
                            .accessibility_label("Refresh installed packages")
                            .disabled(
                                matches!(self.packages.installed, Load::Loading)
                                    || matches!(self.packages.install, Install::Running(_)),
                            )
                            .on_click(move |_, _, cx| {
                                let _ = refresh
                                    .update(cx, |view, cx| view.refresh_installed_packages(cx));
                            }),
                    ),
            );
        let results = div()
            .debug_selector(|| "installed-package-results".into())
            .h(window.viewport_size().height * 0.46)
            .overflow_hidden();
        let names = match &self.packages.installed {
            Load::Idle | Load::Loading => {
                return panel
                    .child(results.child(small_label("Checking for installed packages…", cx)));
            }
            Load::Failed(error) => {
                return panel.child(results.child(small_label(error.clone(), cx)));
            }
            Load::Ready(names) => names,
        };
        let query = search_query(&self.packages.installed_search.input.read(cx).value());
        let names: Vec<_> = names
            .iter()
            .filter(|name| matches_query(name, &query, true))
            .cloned()
            .collect();
        if names.is_empty() {
            let message = if query.is_empty() {
                "No installed packages found. If you installed packages outside Lustrine, try Refresh."
            } else {
                "No matching installed packages. Try a shorter name or clear the search."
            };
            return panel.child(results.child(small_label(message, cx)));
        }

        let sources = self.history.document().package_sources();
        let workspace = workspace.clone();
        let scroll = &self.packages.installed_scroll;
        panel.child(
            results
                .child(
                    uniform_list(List::Installed.id(), names.len(), move |range, _, cx| {
                        let Some(entity) = workspace.upgrade() else {
                            return Vec::new();
                        };
                        let view = entity.read(cx);
                        names[range]
                            .iter()
                            .map(|name| {
                                view.local_package_row(
                                    List::Installed,
                                    name,
                                    sources.get(name),
                                    &workspace,
                                    cx,
                                )
                            })
                            .collect()
                    })
                    .size_full()
                    .track_scroll(scroll),
                )
                .scrollbar(scroll, ScrollbarAxis::Vertical),
        )
    }

    fn local_package_row(
        &self,
        list: List,
        name: &str,
        source: Option<PackageSource>,
        workspace: &WeakEntity<Workspace>,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let target = self.package_target(name);
        let document = self.history.document();
        let enabled = document.packages.contains_key(name);
        let installed = self.packages.is_installed(name);
        let locked_default = enabled && Document::DEFAULT_PACKAGES.contains(&name);
        let valid = valid_package_name(name);
        let busy = self.projects.edits_blocked();
        let status = match (source, enabled) {
            (Some(PackageSource::BuiltIn), true) => {
                Some("Managed entry suspended: loaded by Lustrine")
            }
            (Some(PackageSource::Manual), true) => {
                Some("Managed entry suspended: loaded by custom preamble")
            }
            (Some(PackageSource::BuiltIn), false) => Some("Loaded by Lustrine"),
            (Some(PackageSource::Manual), false) => Some("Loaded by custom preamble"),
            (None, _) if !valid => Some("Unsupported package name"),
            (None, _) if locked_default => Some("Included by default"),
            _ => None,
        };
        let in_enabled_view = matches!(list, List::Enabled);
        let prefix = if in_enabled_view {
            "enabled-package"
        } else {
            "installed-package"
        };
        let shown_name = package_display_name(name);
        let toggle = workspace.clone();
        let toggle_target = target.clone();
        let configure = workspace.clone();
        let curated = !options_for(name).is_empty();
        let id = format!("{prefix}-{name}");
        let row = div().id(id).debug_selector(|| format!("{prefix}-{name}"));
        let row = if in_enabled_view {
            package_row_layout(row)
        } else {
            row.flex()
                .flex_col()
                .flex_shrink_0()
                .gap_1()
                .min_w_0()
                .py_1()
        };
        if document.imported_latex().is_some() {
            return row.child(Label::new(shown_name.to_owned()).text_sm());
        }
        let checkbox = Checkbox::new("package-enabled")
            .debug_selector(|| format!("{prefix}-check-{name}"))
            .when(!in_enabled_view, |checkbox| checkbox.small())
            .label(shown_name.to_owned())
            .accessibility_label(match status {
                Some(status) if !in_enabled_view || locked_default => {
                    format!("{shown_name}: {status}")
                }
                _ if enabled && source.is_some() => {
                    format!("Managed entry for {shown_name}")
                }
                _ => shown_name.to_owned(),
            })
            .when_some(status.filter(|_| !in_enabled_view), |checkbox, status| {
                checkbox.tooltip(status)
            })
            .checked(enabled || source.is_some())
            .disabled(
                busy || locked_default
                    || (!enabled && (!valid || source.is_some() || installed != Some(true))),
            )
            .on_change(move |checked, _, cx| {
                let _ = toggle.update(cx, |view, cx| {
                    view.set_package_enabled(&toggle_target, *checked, cx)
                });
            });
        if !in_enabled_view {
            return row.child(checkbox);
        }
        row.child(
            package_row_detail()
                .child(checkbox)
                .child(package_detail(
                    status.unwrap_or("Enabled in this document"),
                    cx,
                ))
                .when(installed == Some(false), |detail| {
                    detail.child(
                        Label::new("Missing from this TeX installation")
                            .text_sm()
                            .text_color(cx.theme().danger),
                    )
                }),
        )
        .child(package_actions().children(ctan_button(name, curated)).when(
            curated && source.is_none(),
            |actions| {
                actions.child(
                    Button::new("package-options")
                        .debug_selector(|| format!("options-package-{name}"))
                        .outline()
                        .label("Configure…")
                        .accessibility_label(format!("Configure {shown_name}"))
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let _ = configure.update(cx, |view, cx| {
                                view.open_package_options(&target, window, cx)
                            });
                        }),
                )
            },
        ))
    }

    fn browse_packages(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let packages = &self.packages;
        let query = search_query(&packages.repository_search.input.read(cx).value());
        let mut panel = package_view_body().child(
            package_toolbar()
                .child(
                    package_heading(
                        "TeX Live catalog",
                        "Find packages to install on this device.",
                        cx,
                    )
                    .flex_basis(px(240.))
                    .flex_grow_1(),
                )
                .child(
                    div()
                        .debug_selector(|| "repository-package-search".into())
                        .flex_basis(px(260.))
                        .flex_grow_1()
                        .max_w(px(440.))
                        .min_w_0()
                        .child(search_input(List::Repository, &packages.repository_search)),
                ),
        );
        if packages.installer_available == Some(false) {
            panel = panel.child(package_message(
                "Installation unavailable",
                "In-app installs require the TeX Live package manager (tlmgr). It isn’t available for this TeX installation.",
                cx,
            ));
        }
        let progress = match &packages.install {
            Install::Idle | Install::Confirming(_) => None,
            Install::Running(name) => Some((
                "Installing package…",
                format!("Installing {name} and checking local packages."),
            )),
            Install::Finished(name, Ok(())) => {
                let next_step = if self.history.document().imported_latex().is_some() {
                    "To use it, declare the package in your LaTeX source."
                } else {
                    "Use Enabled → Manage installed… to add its packages to this document."
                };
                Some((
                    "Installation complete",
                    format!("Installed {name}. {next_step}"),
                ))
            }
            Install::Finished(name, Err(error)) => Some((
                "Installation failed",
                format!("Could not install {name}: {error}"),
            )),
        };
        panel = panel.children(progress.map(|(title, detail)| package_message(title, detail, cx)));
        match &packages.repository {
            Load::Idle => panel.child(store_search_help(cx)),
            Load::Loading => panel.child(package_message(
                "Loading the TeX Live catalog…",
                "Results will appear here when the catalog is ready.",
                cx,
            )),
            Load::Failed(error) => panel.child(
                package_message(
                    "Couldn’t load the catalog",
                    "Press Return with a search term to retry, or browse CTAN in your browser.",
                    cx,
                )
                .child(package_detail(error.clone(), cx))
                .child(
                    Button::new("browse-ctan")
                        .outline()
                        .self_start()
                        .label("Browse CTAN")
                        .accessibility_label("Browse CTAN in browser")
                        .on_click(|_, _, cx| cx.open_url("https://ctan.org/pkg")),
                ),
            ),
            Load::Ready(catalog) => {
                if let Some(year) = catalog.source.archive_year() {
                    panel = panel.child(package_detail(
                        format!("TeX Live {year} archive · frozen release"),
                        cx,
                    ));
                }
                if query.is_empty() {
                    return panel.child(store_search_help(cx));
                }
                let matches = catalog.packages.iter().filter(|entry| {
                    matches_query(&entry.name, &query, false)
                        || matches_query(&entry.description, &query, false)
                });
                let page = page(matches, packages.repository_page);
                let list = package_view_body().id(List::Repository.id());
                if page.items.is_empty() {
                    return panel.child(list.child(package_message(
                        "No matching packages",
                        "Try a shorter name or a different keyword.",
                        cx,
                    )));
                }
                panel.child(
                    list.child(
                        package_toolbar()
                            .child(package_detail("Press Return to refresh the catalog.", cx))
                            .children(pager(
                                List::Repository,
                                &page,
                                &cx.entity().downgrade(),
                                cx,
                                |packages| &mut packages.repository_page,
                            )),
                    )
                    .child(package_list(
                        cx.theme().border,
                        page.items
                            .into_iter()
                            .map(|entry| self.store_package_row(entry, cx)),
                    )),
                )
            }
        }
    }

    fn store_package_row(
        &self,
        entry: &StorePackage,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let name = entry.name.clone();
        package_row_layout(
            div()
                .id(format!("store-package-{name}"))
                .debug_selector(|| format!("store-package-{name}")),
        )
        .child(
            package_row_detail()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x_3()
                        .gap_y_1()
                        .child(
                            Label::new(name.clone())
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            Label::new(if entry.installed {
                                "Installed in TeX Live"
                            } else {
                                "Not installed in TeX Live"
                            })
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .bg(cx.theme().muted)
                            .rounded_full()
                            .px_2()
                            .py(px(2.)),
                        ),
                )
                .when(!entry.description.is_empty(), |detail| {
                    detail.child(package_detail(entry.description.clone(), cx))
                }),
        )
        .child(
            package_actions()
                .children(ctan_button(&entry.name, false))
                .when(!entry.installed, |actions| {
                    actions.child(
                        Button::new("install-package")
                            .debug_selector(|| format!("install-store-package-{}", entry.name))
                            .outline()
                            .label("Install…")
                            .accessibility_label(format!("Install TeX Live package {name}"))
                            .disabled(!self.packages.installer_ready())
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.confirm_package_install(&name, window, cx)
                            })),
                    )
                }),
        )
    }
}

fn package_view_body() -> Div {
    div().flex().flex_col().gap_4().min_w_0()
}

fn package_toolbar() -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_4()
        .gap_y_3()
}

fn package_heading(
    title: &'static str,
    detail: impl Into<gpui_kit::SharedString>,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap_1()
        .child(Label::new(title).font_weight(FontWeight::SEMIBOLD))
        .child(package_detail(detail, cx))
}

fn package_list(border: Hsla, rows: impl IntoIterator<Item = impl IntoElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .rounded_lg()
        .border_1()
        .border_color(border)
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            div()
                .when(index > 0, |row| row.border_t_1().border_color(border))
                .child(row)
        }))
}

fn package_row_layout(row: Stateful<Div>) -> Stateful<Div> {
    row.flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_4()
        .gap_y_2()
        .px_4()
        .py_3()
}

fn package_row_detail() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_basis(px(220.))
        .flex_grow_1()
        .min_w_0()
        .gap_1()
}

fn package_actions() -> Div {
    div().flex().items_center().gap_2().flex_shrink_0()
}

fn package_message(
    title: &'static str,
    detail: impl Into<gpui_kit::SharedString>,
    cx: &App,
) -> Stateful<Div> {
    div()
        .id(title)
        .flex()
        .flex_col()
        .gap_3()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .px_5()
        .py_4()
        .child(package_heading(title, detail, cx))
}

fn store_search_help(cx: &App) -> Stateful<Div> {
    package_message(
        "Find a package",
        "Search by name or description. Installing adds packages to TeX Live, not to this document.",
        cx,
    )
}

#[track_caller]
fn package_detail(text: impl Into<gpui_kit::SharedString>, cx: &App) -> Label {
    Label::new(text)
        .text_sm()
        .text_color(cx.theme().muted_foreground)
}

#[track_caller]
fn small_label(text: impl Into<gpui_kit::SharedString>, cx: &App) -> Label {
    Label::new(text)
        .text_xs()
        .text_color(cx.theme().muted_foreground)
}

fn search_input(list: List, search: &Search) -> Input {
    Input::new(&search.input)
        .cleanable(true)
        .aria_label(list.search_label())
}

fn search_query(query: &str) -> String {
    query.trim().to_lowercase()
}

fn matches_query(text: &str, query: &str, sty: bool) -> bool {
    text.contains(query)
        || if sty && query.contains('.') {
            format!("{text}.sty").to_lowercase().contains(query)
        } else {
            text.to_lowercase().contains(query)
        }
}

struct Page<T> {
    index: usize,
    count: usize,
    items: Vec<T>,
}

fn page<T>(items: impl Iterator<Item = T> + Clone, requested: usize) -> Page<T> {
    let count = items.clone().count().div_ceil(PAGE_SIZE);
    let index = requested.min(count.saturating_sub(1));
    let items = items.skip(index * PAGE_SIZE).take(PAGE_SIZE).collect();
    Page {
        index,
        count,
        items,
    }
}

fn pager<T>(
    list: List,
    page: &Page<T>,
    workspace: &WeakEntity<Workspace>,
    cx: &App,
    selected_page: fn(&mut Packages) -> &mut usize,
) -> Option<impl IntoElement + use<T>> {
    if page.count < 2 {
        return None;
    }
    let index = page.index;
    let previous = workspace.clone();
    let next = workspace.clone();
    Some(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                Button::new("previous-page")
                    .icon(IconName::ChevronLeft)
                    .rounded(cx.theme().radius_full())
                    .accessibility_label(format!("Previous page: {}", list.search_label()))
                    .disabled(index == 0)
                    .on_click(move |_, _, cx| {
                        let _ = previous.update(cx, |view, cx| {
                            *selected_page(&mut view.packages) = index.saturating_sub(1);
                            cx.notify();
                        });
                    }),
            )
            .child(small_label(
                format!("Page {} of {}", index + 1, page.count),
                cx,
            ))
            .child(
                Button::new("next-page")
                    .icon(IconName::ChevronRight)
                    .rounded(cx.theme().radius_full())
                    .accessibility_label(format!("Next page: {}", list.search_label()))
                    .disabled(index + 1 == page.count)
                    .on_click(move |_, _, cx| {
                        let _ = next.update(cx, |view, cx| {
                            *selected_page(&mut view.packages) = index + 1;
                            cx.notify();
                        });
                    }),
            ),
    )
}

fn package_display_name(id: &str) -> &str {
    match id {
        "babel" => "Babel",
        "biblatex" => "BibLaTeX",
        "hyperref" => "Hyperref",
        "microtype" => "Microtype",
        "pgf" => "PGF",
        "tikz" => "TikZ",
        _ => id,
    }
}

fn ctan_button(name: &str, exact: bool) -> Option<Button> {
    // .sty basenames and TeX Live IDs don't necessarily have matching CTAN IDs.
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+'))
        || name.starts_with("collection-")
        || name.starts_with("scheme-")
    {
        return None;
    }
    let encoded = name.replace('+', "%2B");
    let url = if exact {
        format!("https://ctan.org/pkg/{encoded}")
    } else {
        format!("https://ctan.org/search?phrase={encoded}")
    };
    Some(
        Button::new("package-ctan")
            .ghost()
            .label("CTAN")
            .accessibility_label(format!("Open CTAN documentation for {name}"))
            .on_click(move |_, _, cx| cx.open_url(&url)),
    )
}

fn package_option_row(
    package: &str,
    option: &PackageOption,
    value: Option<&str>,
    busy: bool,
    cx: &mut Context<PackageOptionsDialog>,
) -> impl IntoElement + use<> {
    let controls = match &option.kind {
        OptionKind::Toggle => option_menu(
            package,
            option,
            value,
            &[("true", "On"), ("false", "Off")],
            busy,
            cx,
        )
        .into_any_element(),
        OptionKind::Choice(choices) => {
            option_menu(package, option, value, choices, busy, cx).into_any_element()
        }
        OptionKind::Integer { min, max } => {
            integer_controls(package, option, value, *min..=*max, busy, cx).into_any_element()
        }
    };
    div()
        .id(option.key)
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap_1()
        .p_1()
        .child(Label::new(option.label).text_sm())
        .child(small_label(option.help, cx))
        .child(controls)
}

fn option_menu(
    package: &str,
    option: &PackageOption,
    value: Option<&str>,
    choices: &'static [(&'static str, &'static str)],
    busy: bool,
    cx: &mut Context<PackageOptionsDialog>,
) -> impl IntoElement + use<> {
    let current = value.and_then(|value| choices.iter().position(|&(key, _)| key == value));
    let label = current.map_or(
        if value.is_some() {
            "Invalid value"
        } else {
            "Default"
        },
        |index| choices[index].1,
    );
    let is_default = value.is_none();
    let weak = cx.entity().downgrade();
    let key = option.key;
    Button::new("package-option-value")
        .debug_selector(|| format!("{package}-option-{key}"))
        .label(label)
        .accessibility_label(format!(
            "{} {}: {label}",
            package_display_name(package),
            option.label
        ))
        .dropdown_caret(true)
        .disabled(busy)
        .dropdown_menu(move |menu, _, _| {
            std::iter::once((None, "Reset to package default", is_default))
                .chain(
                    choices.iter().enumerate().map(|(index, &(value, label))| {
                        (Some(value), label, current == Some(index))
                    }),
                )
                .fold(menu, |menu, (value, label, checked)| {
                    let weak = weak.clone();
                    menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                        move |_, _, cx| {
                            let _ = weak.update(cx, |dialog, cx| dialog.set_option(key, value, cx));
                        },
                    ))
                })
        })
}

fn integer_controls(
    package: &str,
    option: &PackageOption,
    value: Option<&str>,
    bounds: std::ops::RangeInclusive<u8>,
    busy: bool,
    cx: &mut Context<PackageOptionsDialog>,
) -> impl IntoElement + use<> {
    let current = value
        .and_then(|value| value.parse::<u8>().ok())
        .filter(|value| bounds.contains(value));
    let text = if let Some(value) = current {
        value.to_string()
    } else if value.is_none() {
        "Default".into()
    } else {
        "Invalid value".into()
    };
    let previous = current
        .and_then(|n| n.checked_sub(1))
        .filter(|n| bounds.contains(n));
    let next = match current {
        Some(n) => n.checked_add(1).filter(|n| bounds.contains(n)),
        None => Some(*bounds.start()),
    };
    let key = option.key;
    let name = format!("{} {}", package_display_name(package), option.label);
    let step = |id, icon, label: &'static str, to: Option<u8>| {
        Button::new(id)
            .icon(icon)
            .rounded(cx.theme().radius_full())
            .accessibility_label(format!("{label} {name}"))
            .disabled(busy || to.is_none())
            .on_click(cx.listener(move |dialog, _, _, cx| {
                if let Some(to) = to {
                    dialog.set_option(key, Some(&to.to_string()), cx);
                }
            }))
    };
    let decrease = step("decrease", IconName::Minus, "Decrease", previous);
    let increase = step(
        "increase",
        IconName::Plus,
        if current.is_some() { "Increase" } else { "Set" },
        next,
    );
    div()
        .id("integer-controls")
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(decrease)
        .child(Label::new(text).text_xs())
        .child(increase)
        .child(
            Button::new("reset")
                .label("Reset")
                .accessibility_label(format!("Reset {name} to the package default"))
                .disabled(busy || value.is_none())
                .on_click(cx.listener(move |dialog, _, _, cx| dialog.set_option(key, None, cx))),
        )
}

#[cfg(test)]
mod tests {
    use gpui::{
        Bounds, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
        WindowBounds, WindowOptions, point, px, size,
    };

    use super::*;
    use crate::workspace::{InstalledCatalog, Projects};

    #[test]
    fn installed_labels_use_package_names_without_file_extensions() {
        assert_eq!(package_display_name("hyperref"), "Hyperref");
        assert_eq!(package_display_name("tikz"), "TikZ");
        assert_eq!(package_display_name("local-custom"), "local-custom");
        for query in ["Hyperref", "hyperref.sty"] {
            assert!(matches_query("hyperref", &search_query(query), true));
        }
    }

    #[test]
    fn package_search_pages_are_bounded_and_clamped() {
        let names = page(0..2000, 5);
        assert_eq!(names.items, (100..120).collect::<Vec<_>>());
        assert_eq!(names.count, 100);
        let last = page(0..21, 100);
        assert_eq!(last.index, 1);
        assert_eq!(last.items, [20]);
        assert_eq!(page(0..0, 100).index, 0);
        assert!(matches_query(
            "Foo-Bar",
            &search_query("  FOO-bar.STY "),
            true
        ));
        assert!(!matches_query("Foo-Bar", "foo-bar.sty", false));
        assert!(matches_query(
            "Symbols for Mathematics",
            "mathematics",
            false
        ));
    }

    #[gpui::test]
    fn packages_panel_keeps_document_controls_usable_when_browse_fails(app: &mut TestAppContext) {
        let data = tempfile::tempdir().unwrap();
        app.background_executor.allow_parking();
        let (window, workspace) = app.update(|cx| {
            gpui_kit::init(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(960.), px(760.)),
                ))),
                ..WindowOptions::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = Workspace::with_projects(
                        Projects::in_directory(data.path().into()),
                        InstalledCatalog::default(),
                        window,
                        cx,
                    );
                    // No real TeX discovery or repository contact in the test.
                    view.packages.installed = Load::Ready(
                        ["xcolor".into(), "geometry".into()]
                            .into_iter()
                            .chain((0..60).map(|i| format!("test-package-{i:02}")))
                            .collect(),
                    );
                    view.packages.installer_available = Some(true);
                    view.packages.load_repository = || {
                        Ok(RepositoryCatalog {
                            source: package_backend::Repository::fixture(),
                            packages: vec![
                                StorePackage {
                                    name: "example-dist".into(),
                                    description: "Test distribution package".into(),
                                    installed: false,
                                },
                                StorePackage {
                                    name: "other-dist".into(),
                                    description: "Another package".into(),
                                    installed: false,
                                },
                            ],
                        })
                    };
                    view
                })
            })
            .unwrap()
        });
        let mut cx = VisualTestContext::from_window(window, app);
        cx.run_until_parked();
        let packages = cx.debug_bounds("packages-tab").unwrap();
        let settings = cx.debug_bounds("settings-tab").unwrap();
        assert!(settings.bottom() <= packages.top());
        cx.simulate_click(packages.center(), Modifiers::default());
        let panel = cx.debug_bounds("packages-panel").unwrap();
        assert!(panel.left() >= packages.right());
        assert!(panel.size.width >= px(540.));
        assert!(cx.debug_bounds("editor-pane").is_none());
        assert!(cx.debug_bounds("packages-enabled-view").is_some());
        assert!(cx.debug_bounds("manage-installed-packages").is_some());
        assert!(cx.debug_bounds("repository-package-search").is_none());
        cx.update(|_, cx| assert!(matches!(workspace.read(cx).packages.repository, Load::Idle)));

        let browse = cx.debug_bounds("packages-browse-tab").unwrap();
        cx.simulate_click(browse.center(), Modifiers::default());
        assert!(cx.debug_bounds("packages-browse-view").is_some());
        assert!(cx.debug_bounds("packages-enabled-view").is_none());
        assert!(cx.debug_bounds("manage-installed-packages").is_none());
        let search = cx.debug_bounds("repository-package-search").unwrap();
        cx.update(|_, cx| assert!(matches!(workspace.read(cx).packages.repository, Load::Idle)));
        cx.simulate_click(search.center(), Modifiers::default());
        cx.simulate_input("test distribution");
        cx.run_until_parked();
        assert!(cx.debug_bounds("store-package-example-dist").is_some());
        assert!(cx.debug_bounds("store-package-other-dist").is_none());
        let install = cx
            .debug_bounds("install-store-package-example-dist")
            .unwrap();
        cx.simulate_click(install.center(), Modifiers::default());
        assert!(app.has_pending_prompt());
        app.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        cx.update(|_, cx| {
            workspace.update(cx, |view, _| {
                assert!(matches!(view.packages.install, Install::Idle));
                assert!(view.history.document().packages.is_empty());
                view.packages.load_repository = || Err("Test failure".into());
            })
        });
        cx.simulate_click(search.center(), Modifiers::default());
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(cx.debug_bounds("repository-package-search").is_some());
        assert!(cx.debug_bounds("store-package-example-dist").is_none());
        cx.update(|_, cx| {
            assert!(matches!(
                workspace.read(cx).packages.repository,
                Load::Failed(_)
            ))
        });
        cx.simulate_click(settings.center(), Modifiers::default());
        for selector in ["document-settings", "page-preset", "font-size"] {
            assert!(cx.debug_bounds(selector).is_some(), "missing {selector}");
        }
        for selector in [
            "packages-panel",
            "packages-enabled-view",
            "manage-installed-packages",
            "enabled-package-geometry",
        ] {
            assert!(cx.debug_bounds(selector).is_none(), "unexpected {selector}");
        }
        cx.simulate_click(packages.center(), Modifiers::default());
        assert!(cx.debug_bounds("packages-browse-view").is_some());
        let enabled = cx.debug_bounds("packages-enabled-tab").unwrap();
        cx.simulate_click(enabled.center(), Modifiers::default());
        assert!(cx.debug_bounds("packages-enabled-view").is_some());
        assert!(cx.debug_bounds("repository-package-search").is_none());
        assert!(cx.debug_bounds("installed-package-xcolor").is_none());
        assert!(cx.debug_bounds("enabled-package-xcolor").is_none());
        let geometry = cx.debug_bounds("enabled-package-check-geometry").unwrap();
        cx.simulate_click(geometry.center(), Modifiers::default());
        assert!(cx.debug_bounds("enabled-package-geometry").is_some());
        cx.update(|_, cx| assert!(workspace.read(cx).history.document().packages.is_empty()));
        let manage = cx.debug_bounds("manage-installed-packages").unwrap();
        cx.simulate_click(manage.center(), Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("installed-package-picker").is_some());
        cx.update(|window, cx| {
            assert!(
                workspace
                    .read(cx)
                    .packages
                    .installed_search
                    .input
                    .focus_handle(cx)
                    .is_focused(window)
            );
        });
        assert!(cx.debug_bounds("installed-package-xcolor").is_none());
        let geometry = cx.debug_bounds("installed-package-check-geometry").unwrap();
        cx.simulate_click(geometry.center(), Modifiers::default());
        cx.update(|_, cx| assert!(workspace.read(cx).history.document().packages.is_empty()));
        let results = cx.debug_bounds("installed-package-results").unwrap();
        cx.simulate_event(ScrollEvent {
            position: results.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-4000.))),
            ..Default::default()
        });
        cx.run_until_parked();
        let last = cx.debug_bounds("installed-package-xcolor").unwrap();
        assert!(results.contains(&last.center()));
        assert!(cx.debug_bounds("installed-package-geometry").is_none());
        let search = cx.debug_bounds("installed-package-search").unwrap();
        cx.simulate_click(search.center(), Modifiers::default());
        cx.simulate_input("xcolor.sty");
        cx.run_until_parked();
        assert!(cx.debug_bounds("installed-package-geometry").is_none());
        let check = cx.debug_bounds("installed-package-check-xcolor").unwrap();
        cx.simulate_click(check.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(
                workspace
                    .read(cx)
                    .history
                    .document()
                    .packages
                    .contains_key("xcolor")
            )
        });
        let done = cx.debug_bounds("done-installed-packages").unwrap();
        cx.simulate_click(done.center(), Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("installed-package-picker").is_none());
        assert!(cx.debug_bounds("enabled-package-xcolor").is_some());
        assert!(cx.debug_bounds("enabled-package-geometry").is_some());
        assert!(cx.debug_bounds("xcolor-option-dvipsnames").is_none());
        let configure = cx.debug_bounds("options-package-xcolor").unwrap();
        cx.simulate_click(configure.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| assert!(window.has_active_dialog(cx)));
        assert!(cx.debug_bounds("package-options-dialog").is_some());
        let option = cx.debug_bounds("xcolor-option-dvipsnames").unwrap();
        cx.simulate_click(option.center(), Modifiers::default());
        cx.simulate_keystrokes("down down enter");
        cx.run_until_parked();
        cx.update(|window, cx| assert!(window.has_active_dialog(cx)));
        let done = cx.debug_bounds("done-package-options").unwrap();
        cx.simulate_click(done.center(), Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("package-options-dialog").is_none());
        cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx));
            workspace.update(cx, |view, cx| {
                assert_eq!(
                    view.history.document().packages["xcolor"]["dvipsnames"],
                    "true"
                );
                assert!(
                    view.source()
                        .text
                        .contains(r"\usepackage[dvipsnames]{xcolor}")
                );
                view.history_step(false, window, cx);
                assert!(view.history.document().packages["xcolor"].is_empty());
                view.history_step(false, window, cx);
                assert!(view.history.document().packages.is_empty());
                view.history_step(true, window, cx);
                assert!(view.history.document().packages["xcolor"].is_empty());
                view.history_step(true, window, cx);
                assert_eq!(
                    view.history.document().packages["xcolor"]["dvipsnames"],
                    "true"
                );
                view.history_step(false, window, cx);
                view.history_step(false, window, cx);
                let geometry = view.package_target("geometry");
                let missing = view.package_target("hyperref");
                let xcolor = view.package_target("xcolor");
                let revision = view.source_revision;
                view.set_package_enabled(&geometry, true, cx);
                view.set_package_enabled(&missing, true, cx);
                assert!(view.history.document().packages.is_empty());
                assert_eq!(view.source_revision, revision);

                view.set_package_enabled(&xcolor, true, cx);
                assert!(view.history.document().packages["xcolor"].is_empty());
                view.set_package_option(&xcolor, "dvipsnames", Some("invalid"), cx);
                assert!(view.history.document().packages["xcolor"].is_empty());
                view.set_package_option(&xcolor, "dvipsnames", Some("true"), cx);
                assert_eq!(
                    view.history.document().packages["xcolor"]["dvipsnames"],
                    "true"
                );
                view.set_package_option(&xcolor, "dvipsnames", None, cx);
                assert!(view.history.document().packages["xcolor"].is_empty());

                view.edit(
                    |document| {
                        document.preamble = r"\usepackage{xcolor}".into();
                        document
                            .packages
                            .insert("hyperref".into(), Default::default());
                    },
                    cx,
                );
                view.set_package_option(&xcolor, "dvipsnames", Some("true"), cx);
                assert!(view.history.document().packages["xcolor"].is_empty());
            })
        });
        cx.run_until_parked();
        let browse = cx.debug_bounds("packages-browse-tab").unwrap();
        cx.simulate_click(browse.center(), Modifiers::default());
        assert!(cx.debug_bounds("packages-browse-view").is_some());
        let editor = cx.debug_bounds("editor-tab").unwrap();
        cx.simulate_click(editor.center(), Modifiers::default());
        assert!(cx.debug_bounds("packages-panel").is_none());
        cx.update(|_, cx| {
            workspace.update(cx, |view, cx| {
                view.sidebar_open = false;
                cx.notify();
            });
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("package-warning").is_some());
        let review = cx.debug_bounds("review-document-packages").unwrap();
        cx.simulate_click(review.center(), Modifiers::default());
        cx.update(|_, cx| {
            let view = workspace.read(cx);
            assert!(!view.sidebar_open);
            assert!(view.active_page == WorkspacePage::Packages);
        });
        assert!(cx.debug_bounds("packages-enabled-view").is_some());
        assert!(cx.debug_bounds("enabled-package-hyperref").is_some());
        assert!(cx.debug_bounds("enabled-package-xcolor").is_some());
        assert!(cx.debug_bounds("enabled-package-geometry").is_some());
        let check = cx.debug_bounds("enabled-package-check-xcolor").unwrap();
        cx.simulate_click(check.center(), Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("enabled-package-xcolor").is_none());
        cx.update(|_, cx| {
            workspace.update(cx, |view, cx| {
                let target = view.package_target("xcolor");
                assert!(!view.history.document().packages.contains_key("xcolor"));
                view.set_package_enabled(&target, true, cx);
                assert!(!view.history.document().packages.contains_key("xcolor"));
            })
        });

        let defaults = Document::new();
        let expected = defaults.packages.clone();
        cx.update(|window, cx| {
            workspace.update(cx, |view, cx| {
                view.replace_document(defaults, window, cx);
                view.packages.installed = Load::Ready(expected.keys().cloned().collect());
                view.packages
                    .installed_search
                    .input
                    .update(cx, |input, cx| {
                        input.set_value("babel", window, cx);
                    });
                view.active_page = WorkspacePage::Packages;
                for name in Document::DEFAULT_PACKAGES {
                    view.set_package_enabled(&view.package_target(name), false, cx);
                }
                assert_eq!(view.history.document().packages, expected);
            });
        });
        cx.run_until_parked();
        let babel = cx.debug_bounds("enabled-package-check-babel").unwrap();
        cx.simulate_click(babel.center(), Modifiers::default());
        assert!(cx.debug_bounds("options-package-babel").is_some());
        let manage = cx.debug_bounds("manage-installed-packages").unwrap();
        cx.simulate_click(manage.center(), Modifiers::default());
        let babel = cx.debug_bounds("installed-package-check-babel").unwrap();
        cx.simulate_click(babel.center(), Modifiers::default());
        cx.update(|_, cx| assert_eq!(workspace.read(cx).history.document().packages, expected));
    }
}
