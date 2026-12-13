use std::{collections::HashMap, mem, ops::Range, rc::Rc};

use gpui_kit::{
    App, AppContext as _, Background, Context, Entity, EntityId, FontWeight,
    InteractiveElement as _, IntoElement, KeyBinding, MouseButton, ParentElement as _, Pixels,
    Point, PromptLevel, Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, WeakEntity, Window,
    assets::IconName,
    base::{
        actions::Confirm,
        input::{Redo, Undo},
        tree_key_context,
    },
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        list::ListItem,
        menu::PopupMenuItem,
        tree::{Tree, TreeEntry, TreeItem, TreeState},
    },
    div,
    prelude::FluentBuilder as _,
    px, relative,
};
use uuid::Uuid;

use crate::document::{BlockKind, Document};

use super::{
    Workspace, document_title,
    menus::{Menu, context_menu, uses_native_menu},
    short_label,
};

const INDENT: Pixels = px(14.);
const DROP_EDGE_FRACTION: f32 = 0.25;
const ADD_SECTION_LABEL: &str = "Add section";

pub(super) struct SectionTree {
    state: Entity<TreeState>,
    document_id: Uuid,
    heading_indices: HashMap<Uuid, usize>,
    heading_kinds: HashMap<Uuid, BlockKind>,
    cached_nodes: Vec<HeadingNode>,
    cached_title: String,
    _state_observation: Subscription,
}

impl SectionTree {
    pub(super) fn new(
        document: &Document,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let headings = heading_nodes(document);
        let (heading_indices, heading_kinds) = heading_maps(&headings);
        let items = tree_items(document, &headings, &HashMap::new());
        let state = cx.new(|cx| {
            let mut state = TreeState::new(cx).items(items);
            state.set_selected_index(Some(0), cx);
            state
        });
        let state_observation = cx.observe_in(&state, window, |view, tree, window, cx| {
            if view.sections.state != tree {
                return;
            }
            if let Some(section) = selected_section(tree.read(cx))
                && section != view.selected_section()
            {
                view.select_section(section, false, window, cx);
            }
            cx.notify();
        });

        Self {
            state,
            document_id: document.id,
            heading_indices,
            heading_kinds,
            cached_nodes: headings,
            cached_title: document_title(document).into(),
            _state_observation: state_observation,
        }
    }

    pub(super) fn sync(&mut self, document: &Document, cx: &mut Context<Workspace>) {
        let same_document = self.document_id == document.id;
        let headings = heading_nodes(document);
        let title = document_title(document);
        if same_document && self.cached_nodes == headings && self.cached_title == title {
            return;
        }
        let (expanded, selected) = if same_document {
            let state = self.state.read(cx);
            (
                expanded_items(state),
                state.selected_item().map(|item| item.id.clone()),
            )
        } else {
            (HashMap::new(), None)
        };

        let (heading_indices, heading_kinds) = heading_maps(&headings);
        let items = tree_items(document, &headings, &expanded);
        self.state.update(cx, |state, cx| {
            state.set_items(items, cx);
            let index = selected.as_ref().and_then(|id| state.index_of(id));
            state.set_selected_index(index, cx);
        });

        self.document_id = document.id;
        self.heading_indices = heading_indices;
        self.heading_kinds = heading_kinds;
        self.cached_nodes = headings;
        self.cached_title = title.into();
    }

    pub(super) fn render(
        &self,
        document: &Document,
        active_section: Option<Uuid>,
        busy: bool,
        cx: &mut Context<Workspace>,
    ) -> impl IntoElement {
        let workspace = cx.entity().downgrade();
        let jump_workspace = workspace.clone();
        let heading_indices = self.heading_indices.clone();
        let heading_kinds = self.heading_kinds.clone();
        let menu_workspace = workspace.clone();
        let native_document = document.imported_latex().is_none();
        let tree_state = self.state.downgrade();
        let tree_id = self.state.entity_id();
        let native_menus = uses_native_menu();
        let row_menu = Rc::new(move |entry: &TreeEntry| {
            section_row_menu(
                entry,
                &menu_workspace,
                tree_id,
                &heading_kinds,
                native_document,
                busy,
            )
        });
        let native_row_menu = row_menu.clone();
        let active_id =
            active_section.map_or_else(|| document_root_id(document.id), |id| id.to_string());
        let visible_active = gpui_kit::SharedString::from(active_id.clone());
        let tree = Tree::new(&self.state, move |index, entry, selected, _, cx| {
            let item_id = entry.item().id.clone();
            let is_document = entry.is_root();
            let section_id = if is_document {
                None
            } else {
                Uuid::parse_str(item_id.as_ref()).ok()
            };
            let selector = if is_document {
                "current-document".to_owned()
            } else if let Some(id) = section_id {
                heading_indices.get(&id).map_or_else(
                    || format!("section-{id}"),
                    |block_index| format!("outline-heading-{block_index}"),
                )
            } else {
                format!("section-entry-{index}")
            };
            let label = entry.item().label.clone();
            let depth = entry.depth();
            let click_workspace = jump_workspace.clone();
            let click_tree = tree_state.clone();
            let disclosure_tree = tree_state.clone();
            let active = visible_active.clone();

            ListItem::new(("section-tree-entry", index))
                .debug_selector(move || selector.clone())
                .accessibility_label(label.clone())
                .disabled(busy)
                .when(!busy, |row| {
                    draggable_row(
                        row,
                        tree_id,
                        section_id,
                        label.clone(),
                        jump_workspace.clone(),
                    )
                })
                // Kit requires a ListItem here; handle native clicks before its popup wrapper.
                .when(native_menus, |row| {
                    let menu = native_row_menu.clone();
                    let tree = tree_state.clone();
                    let id = item_id.clone();
                    row.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                        cx.stop_propagation();
                        let Some(tree) = tree.upgrade() else { return };
                        let Some(entry) = tree
                            .read(cx)
                            .entry(index)
                            .filter(|entry| entry.item().id == id && !entry.is_disabled())
                        else {
                            return;
                        };
                        let menu = menu(entry);
                        menu.show(event.position, window, cx);
                    })
                })
                .h_8()
                .pl_2()
                .rounded(cx.theme().radius)
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .child(div().w(INDENT * depth as f32).flex_shrink_0())
                        .child(div().w_5().flex_shrink_0().when(entry.is_folder(), |slot| {
                            let label = if entry.is_expanded() {
                                "Collapse"
                            } else {
                                "Expand"
                            };
                            slot.child(
                                Button::new(("section-disclosure", index))
                                    .debug_selector(|| format!("section-disclosure-{index}"))
                                    .ghost()
                                    .xsmall()
                                    .rounded(cx.theme().radius_full())
                                    .icon(if entry.is_expanded() {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    })
                                    .accessibility_label(format!("{label} {}", entry.item().label))
                                    .disabled(busy)
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        let _ = disclosure_tree.update(cx, |state, cx| {
                                            toggle_branch(state, &item_id, &active, cx)
                                        });
                                    }),
                            )
                        }))
                        .when(is_document, |row| {
                            row.child(
                                div().flex_shrink_0().mr_1p5().child(
                                    Icon::new(IconName::FileText)
                                        .small()
                                        .text_color(cx.theme().muted_foreground),
                                ),
                            )
                        })
                        .child(
                            div()
                                .debug_selector(|| format!("section-label-{index}"))
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .when(is_document || selected, |label| {
                                    label.font_weight(FontWeight::SEMIBOLD)
                                })
                                .when(!is_document && !selected && depth > 1, |label| {
                                    label.text_color(cx.theme().muted_foreground)
                                })
                                .child(label),
                        ),
                )
                .on_click(move |_, window, cx| {
                    // A file row selects its editor; only the disclosure button folds children.
                    cx.stop_propagation();
                    let _ = click_tree
                        .update(cx, |state, cx| state.set_selected_index(Some(index), cx));
                    let _ = click_workspace.update(cx, |this, cx| {
                        this.jump_to_section(section_id, window, cx);
                    });
                })
        });
        let tree = if native_menus {
            tree
        } else {
            tree.context_menu(move |_, entry, menu, _, _| row_menu(entry).into_popup(menu))
        }
        .flex_1()
        .min_h_0();

        let root_id = document_root_id(document.id);
        let selected = self
            .state
            .read(cx)
            .selected_item()
            .map(|item| item.id.clone());
        let add_action = selected
            .or_else(|| Some(active_id.into()))
            .and_then(|selected| {
                let (parent, kind) = if selected.as_ref() == root_id {
                    (None, None)
                } else {
                    let id = Uuid::parse_str(selected.as_ref()).ok()?;
                    (Some(id), Some(*self.heading_kinds.get(&id)?))
                };
                child_kind_and_label(kind).map(|(_, label)| (parent, label))
            });
        let action = add_action.map(|(parent, label)| {
            let action_workspace = workspace.clone();
            Button::new("add-section-child")
                .debug_selector(|| "add-section-child".into())
                .ghost()
                .w_full()
                .icon(IconName::Plus)
                .label(label)
                .accessibility_label(label)
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    let _ = action_workspace.update(cx, |this, cx| {
                        this.add_section_child(parent, window, cx);
                    });
                })
        });

        let state = self.state.clone();
        let tree = div()
            .id("section-tree-list")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .px_2()
            .pt_2()
            .capture_action(cx.listener(move |this, _: &Confirm, window, cx| {
                // Popup menus live inside the tree and also use Confirm.
                if busy || !tree_has_focus(window) {
                    return;
                }
                if let Some(section) = selected_section(state.read(cx)) {
                    this.jump_to_section(section, window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Undo, window, cx| {
                if tree_has_focus(window) {
                    this.history_step(false, window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Redo, window, cx| {
                if tree_has_focus(window) {
                    this.history_step(true, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(tree);
        let panel = div()
            .id("section-tree-panel")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .w_full()
            .child(tree)
            .when_some(action, |this, action| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .border_t_1()
                        .border_color(cx.theme().sidebar_border)
                        .px_3()
                        .pt_2()
                        .pb_3()
                        .child(action),
                )
            });
        context_menu(panel, move |_, _| {
            // The tree's row menus consume right-clicks before the panel sees them.
            Menu::new().item(add_section_menu_item(
                workspace.clone(),
                tree_id,
                None,
                ADD_SECTION_LABEL,
                busy,
            ))
        })
    }

    pub(super) fn kind(&self, section: Uuid) -> Option<BlockKind> {
        self.heading_kinds.get(&section).copied()
    }

    pub(super) fn reveal_moved(&self, moved: Uuid, active: Option<Uuid>, cx: &mut App) {
        let active = active
            .map_or_else(|| document_root_id(self.document_id), |id| id.to_string())
            .into();
        self.state.update(cx, |state, cx| {
            state.reveal_item(&moved.to_string().into(), ScrollStrategy::Nearest, cx);
            state.set_selected_index(state.index_of(&active), cx);
        });
    }

    pub(super) fn show(&self, section: Option<Uuid>, cx: &mut App) {
        let item_id = section
            .map_or_else(|| document_root_id(self.document_id), |id| id.to_string())
            .into();
        self.state.update(cx, |state, cx| {
            if state.selected_item().is_some_and(|item| item.id == item_id) {
                return;
            }
            state.reveal_item(&item_id, ScrollStrategy::Center, cx);
            if let Some(index) = state.index_of(&item_id) {
                state.set_selected_index(Some(index), cx);
            }
        });
    }
}

fn section_row_menu(
    entry: &TreeEntry,
    menu_workspace: &WeakEntity<Workspace>,
    tree_id: EntityId,
    heading_kinds: &HashMap<Uuid, BlockKind>,
    native_document: bool,
    busy: bool,
) -> Menu {
    let mut menu = Menu::new();
    let (section, kind) = if entry.is_root() {
        (None, None)
    } else {
        let Some((id, kind)) = Uuid::parse_str(entry.item().id.as_ref())
            .ok()
            .and_then(|id| heading_kinds.get(&id).map(|&kind| (id, kind)))
        else {
            return menu;
        };
        (Some(id), Some(kind))
    };
    if let Some((_, label)) = child_kind_and_label(kind) {
        menu = menu.item(add_section_menu_item(
            menu_workspace.clone(),
            tree_id,
            section,
            label,
            busy,
        ));
    }
    if section.is_some() || native_document {
        let workspace = menu_workspace.clone();
        let label = if section.is_some() {
            "Rename…"
        } else {
            "Rename document…"
        };
        menu = menu.item(
            PopupMenuItem::new(label)
                .icon(IconName::CaseSensitive)
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    let _ = workspace.update(cx, |this, cx| {
                        if this.sections.state.entity_id() == tree_id {
                            this.rename_section(section, window, cx);
                        }
                    });
                }),
        );
    }
    if let Some(section) = section {
        let workspace = menu_workspace.clone();
        let label = short_label(&entry.item().label);
        menu = menu.item(
            PopupMenuItem::new("Remove section…")
                .icon(IconName::Delete)
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    let _ = workspace.update(cx, |this, cx| {
                        if this.sections.state.entity_id() == tree_id {
                            this.confirm_remove_section(section, &label, window, cx);
                        }
                    });
                }),
        );
    }
    menu
}

fn add_section_menu_item(
    workspace: WeakEntity<Workspace>,
    tree_id: EntityId,
    parent: Option<Uuid>,
    label: &'static str,
    busy: bool,
) -> PopupMenuItem {
    PopupMenuItem::new(label)
        .icon(IconName::Plus)
        .disabled(busy)
        .on_click(move |_, window, cx| {
            let _ = workspace.update(cx, |this, cx| {
                if this.sections.state.entity_id() == tree_id {
                    this.add_section_child(parent, window, cx);
                }
            });
        })
}

#[derive(Clone, Copy)]
struct SectionDrag {
    tree_id: EntityId,
    section: Uuid,
}

struct SectionDragPreview {
    label: SharedString,
    grab_offset: Point<Pixels>,
}

impl Render for SectionDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI places the preview origin at cursor - grab_offset. Offset a
        // fixed-width guide back to the cursor so the label's size is stable.
        let max_width = px(220.);
        div().size_0().child(
            div()
                .absolute()
                .left(self.grab_offset.x)
                .top(self.grab_offset.y)
                .w(max_width)
                .h_0()
                .flex()
                .items_start()
                .child(
                    div()
                        .debug_selector(|| "section-drag-preview".into())
                        .max_w(max_width)
                        .truncate()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .text_color(cx.theme().foreground)
                        .px_3()
                        .py_1()
                        .child(self.label.clone()),
                ),
        )
    }
}

fn draggable_row(
    row: ListItem,
    tree_id: EntityId,
    section: Option<Uuid>,
    label: SharedString,
    workspace: WeakEntity<Workspace>,
) -> ListItem {
    row.when_some(section, |row, section| {
        row.on_drag(
            SectionDrag { tree_id, section },
            move |_, grab_offset, _, cx| {
                cx.new(|_| SectionDragPreview {
                    label: label.clone(),
                    grab_offset,
                })
            },
        )
    })
    .suffix(move |_, cx| {
        // The suffix is laid out against the full ListItem, not its indented label.
        let zones = div().absolute().inset_0();
        let highlight = cx.theme().tokens.drop_target.into();
        let edge = relative(DROP_EDGE_FRACTION);
        let drop_zone = |target| section_drop_zone(target, workspace.clone(), highlight);
        match section {
            Some(section) => zones
                .child(drop_zone(SectionDrop::Before(section)).top_0().h(edge))
                .child(
                    drop_zone(SectionDrop::Into(Some(section)))
                        .top(edge)
                        .bottom(edge),
                )
                .child(drop_zone(SectionDrop::After(section)).bottom_0().h(edge)),
            None => zones.child(drop_zone(SectionDrop::Into(None)).inset_0()),
        }
    })
}

fn section_drop_zone(
    target: SectionDrop,
    workspace: WeakEntity<Workspace>,
    highlight: Background,
) -> gpui_kit::Div {
    let hover_workspace = workspace.clone();
    div()
        .absolute()
        .left_0()
        .right_0()
        .when(matches!(target, SectionDrop::Into(Some(_))), |zone| {
            // Percentages are relative to the center zone. Extend only the
            // highlight into the two edge zones, not the drop hitbox.
            let overlap = relative(-DROP_EDGE_FRACTION / (1. - 2. * DROP_EDGE_FRACTION));
            zone.opacity(0.).child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(overlap)
                    .bottom(overlap)
                    .bg(highlight),
            )
        })
        .drag_over::<SectionDrag>(move |style, drag, _, cx| {
            let valid = hover_workspace
                .upgrade()
                .is_some_and(|view| view.read(cx).section_drop_plan(drag, target).is_some());
            if !valid {
                return style;
            }
            match target {
                SectionDrop::Before(_) => style.border_t_2().border_color(cx.theme().drag_border),
                SectionDrop::Into(Some(_)) => style.opacity(1.),
                SectionDrop::Into(None) => style.bg(highlight),
                SectionDrop::After(_) => style.border_b_2().border_color(cx.theme().drag_border),
            }
        })
        .on_drop(move |drag: &SectionDrag, window, cx| {
            let _ = workspace.update(cx, |this, cx| {
                if this.section_drop_plan(drag, target).is_some() {
                    this.move_section(drag.section, target, window, cx);
                }
            });
        })
}

fn tree_has_focus(window: &Window) -> bool {
    window
        .context_stack()
        .last()
        .is_some_and(|context| context.contains(tree_key_context()))
}

impl Workspace {
    pub(crate) fn bind_section_history_keys(cx: &mut App) {
        let [undo, redo] = if cfg!(target_os = "macos") {
            ["cmd-z", "cmd-shift-z"]
        } else {
            ["ctrl-z", "ctrl-y"]
        };
        let context = Some(tree_key_context());
        cx.bind_keys([
            KeyBinding::new(undo, Undo, context),
            KeyBinding::new(redo, Redo, context),
        ]);
    }

    fn section_drop_plan(&self, drag: &SectionDrag, target: SectionDrop) -> Option<SectionMove> {
        if self.sections.state.entity_id() != drag.tree_id || self.projects.edits_blocked() {
            return None;
        }
        SectionMove::plan(self.history.document(), drag.section, target)
    }

    fn confirm_remove_section(
        &mut self,
        section: Uuid,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.edits_blocked() {
            return;
        }
        let tree_id = self.sections.state.entity_id();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Remove “{label}”?"),
            Some("This removes the section, its source, and all nested sections. You can undo this change."),
            &["Remove", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if answer.await == Ok(0) {
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.sections.state.entity_id() == tree_id {
                        this.remove_section(section, window, cx);
                    }
                });
            }
        })
        .detach();
    }
}

fn toggle_branch(
    state: &mut TreeState,
    id: &gpui_kit::SharedString,
    active: &gpui_kit::SharedString,
    cx: &mut Context<TreeState>,
) {
    let Some(branch) = state.index_of(id).and_then(|index| state.entry(index)) else {
        return;
    };
    if !branch.is_folder() {
        return;
    }
    let mut expanded = expanded_items(state);
    expanded.insert(id.to_string(), !branch.is_expanded());
    let Some(root) = state.entry(0) else { return };
    fn set_expansion(item: TreeItem, expanded: &HashMap<String, bool>) -> TreeItem {
        let is_expanded = expanded.get(item.id.as_ref()).copied().unwrap_or(true);
        let mut item = item.expanded(is_expanded);
        item.children = mem::take(&mut item.children)
            .into_iter()
            .map(|child| set_expansion(child, expanded))
            .collect();
        item
    }
    let root = set_expansion(root.item().clone(), &expanded);
    state.set_items(vec![root], cx);
    // A folded folder can hide the open section without closing its editor.
    state.set_selected_index(state.index_of(active), cx);
}

fn selected_section(state: &TreeState) -> Option<Option<Uuid>> {
    let entry = state.selected_entry()?;
    if entry.is_root() {
        Some(None)
    } else {
        Uuid::parse_str(entry.item().id.as_ref()).ok().map(Some)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HeadingNode {
    block_index: usize,
    parent: Option<usize>,
    id: Uuid,
    kind: BlockKind,
    label: String,
}

fn heading_nodes(document: &Document) -> Vec<HeadingNode> {
    let mut nodes = Vec::new();
    let mut ancestors: Vec<(usize, usize)> = Vec::new();

    for (block_index, block) in document.blocks.iter().enumerate() {
        let Some(level) = heading_level(block.kind) else {
            continue;
        };

        while ancestors
            .last()
            .is_some_and(|(ancestor_level, _)| *ancestor_level >= level)
        {
            ancestors.pop();
        }
        let parent = ancestors.last().map(|(_, node_index)| *node_index);
        let label = if block.text.trim().is_empty() {
            match block.kind {
                BlockKind::Heading => "Untitled section",
                BlockKind::Subheading => "Untitled subsection",
                _ => "Untitled subsubsection",
            }
            .to_owned()
        } else {
            block.text.trim().to_owned()
        };
        let node_index = nodes.len();
        nodes.push(HeadingNode {
            block_index,
            parent,
            id: block.id,
            kind: block.kind,
            label,
        });
        ancestors.push((level, node_index));
    }

    nodes
}

fn heading_maps(headings: &[HeadingNode]) -> (HashMap<Uuid, usize>, HashMap<Uuid, BlockKind>) {
    let indices = headings
        .iter()
        .map(|heading| (heading.id, heading.block_index))
        .collect();
    let kinds = headings
        .iter()
        .map(|heading| (heading.id, heading.kind))
        .collect();
    (indices, kinds)
}

fn tree_items(
    document: &Document,
    headings: &[HeadingNode],
    expanded: &HashMap<String, bool>,
) -> Vec<TreeItem> {
    let mut pending_children = (0..headings.len()).map(|_| Vec::new()).collect::<Vec<_>>();
    let mut root_children = Vec::new();

    for (node_index, heading) in headings.iter().enumerate().rev() {
        let id = heading.id.to_string();
        let children = mem::take(&mut pending_children[node_index]);
        let mut item = TreeItem::new(id.clone(), heading.label.clone())
            .expanded(expanded.get(&id).copied().unwrap_or(true));
        item.children = children;
        item.children.reverse();

        if let Some(parent) = heading.parent {
            pending_children[parent].push(item);
        } else {
            root_children.push(item);
        }
    }
    root_children.reverse();

    let root_id = document_root_id(document.id);
    let mut root = TreeItem::new(root_id.clone(), document_title(document))
        .expanded(expanded.get(&root_id).copied().unwrap_or(true));
    root.children = root_children;
    vec![root]
}

fn expanded_items(state: &TreeState) -> HashMap<String, bool> {
    let Some(root) = state.entry(0).filter(|entry| entry.is_root()) else {
        return HashMap::new();
    };
    let mut expanded = HashMap::new();
    let mut pending = vec![root.item()];

    while let Some(item) = pending.pop() {
        expanded.insert(item.id.to_string(), item.is_expanded());
        pending.extend(item.children.iter());
    }

    expanded
}

fn document_root_id(id: Uuid) -> String {
    format!("document:{id}")
}

const HEADING_KINDS: [BlockKind; 3] = [
    BlockKind::Heading,
    BlockKind::Subheading,
    BlockKind::Subsubheading,
];

fn heading_level(kind: BlockKind) -> Option<usize> {
    HEADING_KINDS.iter().position(|&heading| heading == kind)
}

#[derive(Clone, Copy)]
pub(super) enum SectionDrop {
    Before(Uuid),
    Into(Option<Uuid>),
    After(Uuid),
}

pub(super) struct SectionMove {
    branch: Range<usize>,
    insertion: usize,
    source_level: usize,
    target_level: usize,
}

impl SectionMove {
    pub(super) fn plan(document: &Document, section: Uuid, drop: SectionDrop) -> Option<Self> {
        let branch = section_branch(document, section)?;
        let source_level = heading_level(document.blocks[branch.start].kind)?;
        let (insertion, target_level) = match drop {
            SectionDrop::Into(None) => (document.blocks.len(), 0),
            SectionDrop::Before(target)
            | SectionDrop::After(target)
            | SectionDrop::Into(Some(target)) => {
                let target = section_branch(document, target)?;
                if branch.contains(&target.start) {
                    return None;
                }
                let level = heading_level(document.blocks[target.start].kind)?;
                match drop {
                    SectionDrop::Before(_) => (target.start, level),
                    SectionDrop::After(_) => (target.end, level),
                    SectionDrop::Into(_) => (target.end, level + 1),
                }
            }
        };
        if (branch.start..=branch.end).contains(&insertion) && source_level == target_level {
            return None;
        }
        if document.blocks[branch.clone()]
            .iter()
            .filter_map(|block| heading_level(block.kind))
            .any(|level| level - source_level + target_level >= HEADING_KINDS.len())
        {
            return None;
        }
        Some(Self {
            branch,
            insertion,
            source_level,
            target_level,
        })
    }

    pub(super) fn apply(self, document: &mut Document) {
        let Self {
            branch,
            insertion,
            source_level,
            target_level,
        } = self;
        let count = branch.len();
        if source_level != target_level {
            for block in &mut document.blocks[branch.clone()] {
                if let Some(level) = heading_level(block.kind) {
                    block.kind = HEADING_KINDS[level - source_level + target_level];
                }
            }
        }
        // Insertion is measured before removal. Rotate only the affected interval.
        if insertion < branch.start {
            document.blocks[insertion..branch.end].rotate_right(count);
        } else if insertion > branch.end {
            document.blocks[branch.start..insertion].rotate_left(count);
        }
    }
}

fn child_kind_and_label(parent: Option<BlockKind>) -> Option<(BlockKind, &'static str)> {
    match parent {
        None => Some((BlockKind::Heading, ADD_SECTION_LABEL)),
        Some(BlockKind::Heading) => Some((BlockKind::Subheading, "Add subsection")),
        Some(BlockKind::Subheading) => Some((BlockKind::Subsubheading, "Add subsubsection")),
        _ => None,
    }
}

pub(super) fn child_insertion(
    document: &Document,
    parent: Option<Uuid>,
) -> Option<(usize, BlockKind)> {
    let Some(parent) = parent else {
        return Some((document.blocks.len(), BlockKind::Heading));
    };
    let branch = section_branch(document, parent)?;
    let (kind, _) = child_kind_and_label(Some(document.blocks[branch.start].kind))?;
    Some((branch.end, kind))
}

pub(super) fn section_branch(document: &Document, section: Uuid) -> Option<Range<usize>> {
    let start = document
        .blocks
        .iter()
        .position(|block| block.id == section)?;
    let level = heading_level(document.blocks[start].kind)?;
    let end = document.blocks[start + 1..]
        .iter()
        .position(|block| heading_level(block.kind).is_some_and(|next| next <= level))
        .map_or(document.blocks.len(), |offset| start + 1 + offset);
    Some(start..end)
}

pub(super) fn section_parent(document: &Document, heading_index: usize) -> Option<Uuid> {
    let level = heading_level(document.blocks[heading_index].kind)?;
    document.blocks[..heading_index]
        .iter()
        .rev()
        .find(|block| heading_level(block.kind).is_some_and(|previous| previous < level))
        .map(|block| block.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Block;

    #[test]
    fn heading_hierarchy_uses_nearest_lower_preceding_level() {
        let mut document = Document::new();
        document.blocks = vec![
            Block::new(BlockKind::Subsubheading),
            Block::new(BlockKind::Heading),
            Block::new(BlockKind::Subsubheading),
            Block::new(BlockKind::Subheading),
            Block::new(BlockKind::Subsubheading),
            Block::new(BlockKind::Heading),
        ];

        let nodes = heading_nodes(&document);
        assert_eq!(
            nodes
                .iter()
                .map(|node| (node.block_index, node.parent))
                .collect::<Vec<_>>(),
            vec![
                (0, None),
                (1, None),
                (2, Some(1)),
                (3, Some(1)),
                (4, Some(3)),
                (5, None),
            ]
        );
    }

    #[test]
    fn child_insertion_follows_parent_subtree_and_respects_levels() {
        let mut document = Document::new();
        let top = Block::new(BlockKind::Heading);
        let mid = Block::new(BlockKind::Subheading);
        let low = Block::new(BlockKind::Subsubheading);
        let next_mid = Block::new(BlockKind::Subheading);
        let next_top = Block::new(BlockKind::Heading);
        let (top_id, mid_id, low_id, next_mid_id, next_top_id) =
            (top.id, mid.id, low.id, next_mid.id, next_top.id);
        document.blocks = vec![
            Block::new(BlockKind::Paragraph),
            top,
            mid,
            low,
            Block::new(BlockKind::Paragraph),
            next_mid,
            next_top,
        ];

        assert_eq!(
            child_insertion(&document, None),
            Some((document.blocks.len(), BlockKind::Heading))
        );
        assert_eq!(
            child_insertion(&document, Some(top_id)),
            Some((6, BlockKind::Subheading))
        );
        assert_eq!(
            child_insertion(&document, Some(mid_id)),
            Some((5, BlockKind::Subsubheading))
        );
        assert_eq!(
            child_insertion(&document, Some(low_id)),
            None,
            "subsubheadings cannot create a fourth level"
        );
        assert_eq!(
            child_insertion(&document, Some(next_mid_id)),
            Some((6, BlockKind::Subsubheading))
        );
        assert_eq!(
            child_insertion(&document, Some(next_top_id)),
            Some((document.blocks.len(), BlockKind::Subheading))
        );
    }
}
