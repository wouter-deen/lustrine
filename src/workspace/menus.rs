use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Styled, Window,
    component::{
        button::Button,
        menu::{PopupMenu, PopupMenuItem},
    },
};

#[cfg(not(all(target_os = "macos", not(test))))]
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _};

pub(super) struct Menu {
    items: Vec<PopupMenuItem>,
}

impl Menu {
    pub(super) fn new() -> Self {
        Self { items: Vec::new() }
    }

    pub(super) fn item(mut self, item: PopupMenuItem) -> Self {
        self.items.push(item);
        self
    }

    pub(super) fn separator(self) -> Self {
        self.item(PopupMenuItem::Separator)
    }

    pub(super) fn into_popup(self, popup: PopupMenu) -> PopupMenu {
        self.items
            .into_iter()
            .fold(popup, |popup, item| match item {
                PopupMenuItem::Separator => popup.separator(),
                item => popup.item(item),
            })
    }

    /// For row triggers that provide their own popup fallback.
    pub(super) fn show(self, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
        #[cfg(all(target_os = "macos", not(test)))]
        native::show(self, position, window, cx);
        #[cfg(not(all(target_os = "macos", not(test))))]
        let _ = (self, position, window, cx);
    }
}

pub(super) fn uses_native_menu() -> bool {
    cfg!(all(target_os = "macos", not(test)))
}

#[track_caller]
pub(super) fn context_menu<E>(
    element: E,
    build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
) -> AnyElement
where
    E: InteractiveElement + ParentElement + Styled + IntoElement + 'static,
{
    #[cfg(all(target_os = "macos", not(test)))]
    return element
        .on_mouse_down(gpui_kit::MouseButton::Right, move |event, window, cx| {
            cx.stop_propagation();
            build(window, cx).show(event.position, window, cx);
        })
        .into_any_element();

    #[cfg(not(all(target_os = "macos", not(test))))]
    element
        .context_menu(move |popup, window, cx| build(window, cx).into_popup(popup))
        .into_any_element()
}

pub(super) fn menu_button(
    button: Button,
    build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
) -> AnyElement {
    #[cfg(all(target_os = "macos", not(test)))]
    return native::button(button, build);

    #[cfg(not(all(target_os = "macos", not(test))))]
    button
        .dropdown_menu(move |popup, window, cx| build(window, cx).into_popup(popup))
        .into_any_element()
}

pub(super) fn init(cx: &mut App) {
    #[cfg(all(target_os = "macos", not(test)))]
    native::init(cx);
    #[cfg(not(all(target_os = "macos", not(test))))]
    let _ = cx;
}

#[cfg(all(target_os = "macos", not(test)))]
mod native {
    use std::{cell::Cell, panic::Location, rc::Rc};

    use gpui_kit::{
        Action, AnyWindowHandle, Bounds, ClickEvent, Element, ElementId, Global, GlobalElementId,
        InspectorElementId, LayoutId, NoAction, component::native_menu::NativeMenu,
    };

    use super::*;

    type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

    #[derive(Action, Clone, PartialEq)]
    #[action(namespace = lustrine, no_json, no_register)]
    struct SelectMenuItem {
        generation: u64,
        window: AnyWindowHandle,
        index: usize,
    }

    // Kit has no dismissal callback. Keep at most the latest menu's handlers,
    // and release them as soon as one is selected or another menu replaces them.
    #[derive(Default)]
    struct LatestMenu {
        generation: u64,
        window: Option<AnyWindowHandle>,
        handlers: Vec<Handler>,
    }

    impl Global for LatestMenu {}

    pub(super) fn init(cx: &mut App) {
        if cx.has_global::<LatestMenu>() {
            return;
        }
        cx.set_global(LatestMenu::default());
        cx.on_action(|selected: &SelectMenuItem, cx| {
            let selected = selected.clone();
            // GPUI temporarily removes the window from the app during action dispatch.
            cx.defer(move |cx| {
                let latest = cx.global_mut::<LatestMenu>();
                if latest.generation != selected.generation
                    || latest.window != Some(selected.window)
                    || selected.index >= latest.handlers.len()
                {
                    return;
                }
                let handler = std::mem::take(&mut latest.handlers).swap_remove(selected.index);
                // The handle never falls back to another window if its origin was closed.
                let _ = selected.window.update(cx, |_, window, cx| {
                    handler(&ClickEvent::default(), window, cx);
                });
            });
        });
    }

    pub(super) fn show(menu: Menu, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let handle = window.window_handle();
        let latest = cx.global_mut::<LatestMenu>();
        latest.generation = latest.generation.wrapping_add(1);
        latest.window = Some(handle);
        latest.handlers.clear();

        let mut native = NativeMenu::new();
        for item in menu.items {
            native = match item {
                PopupMenuItem::Separator => native.separator(),
                PopupMenuItem::Label(label) => {
                    native.menu_with_disabled(label, true, Box::new(NoAction))
                }
                PopupMenuItem::Item {
                    label,
                    icon,
                    disabled,
                    checked,
                    action,
                    handler,
                    ..
                } => {
                    let disabled = disabled || (handler.is_none() && action.is_none());
                    let action: Box<dyn Action> = if disabled {
                        Box::new(NoAction)
                    } else if let Some(handler) = handler {
                        // Like PopupMenu, prefer the handler when both are supplied.
                        let index = latest.handlers.len();
                        latest.handlers.push(handler);
                        Box::new(SelectMenuItem {
                            generation: latest.generation,
                            window: handle,
                            index,
                        })
                    } else {
                        action.unwrap_or_else(|| Box::new(NoAction))
                    };
                    if let Some(icon) = icon {
                        native.menu_with_icon_disabled(label, icon, disabled, action)
                    } else if checked && !disabled {
                        native.menu_with_check(label, true, action)
                    } else {
                        native.menu_with_disabled(label, disabled, action)
                    }
                }
                // These Kit-specific items have no flat native representation.
                PopupMenuItem::ElementItem { .. } | PopupMenuItem::Submenu { .. } => native,
            };
        }
        native.show(position, window, cx);
    }

    pub(super) fn button(
        button: Button,
        build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    ) -> AnyElement {
        let anchor = Rc::new(Cell::new(None));
        let click_anchor = anchor.clone();
        let button = button.on_click(move |event, window, cx| {
            cx.stop_propagation();
            let position = click_anchor.get().unwrap_or_else(|| event.position());
            build(window, cx).show(position, window, cx);
        });
        ButtonAnchor {
            button: button.into_any_element(),
            anchor,
        }
        .into_any_element()
    }

    // Observe the button's actual bounds without adding a node to its layout.
    struct ButtonAnchor {
        button: AnyElement,
        anchor: Rc<Cell<Option<Point<Pixels>>>>,
    }

    impl Element for ButtonAnchor {
        type RequestLayoutState = ();
        type PrepaintState = ();

        fn id(&self) -> Option<ElementId> {
            None
        }

        fn source_location(&self) -> Option<&'static Location<'static>> {
            None
        }

        fn request_layout(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            window: &mut Window,
            cx: &mut App,
        ) -> (LayoutId, ()) {
            (self.button.request_layout(window, cx), ())
        }

        fn prepaint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            bounds: Bounds<Pixels>,
            _: &mut (),
            window: &mut Window,
            cx: &mut App,
        ) {
            self.anchor.set(Some(bounds.bottom_left()));
            self.button.prepaint(window, cx);
        }

        fn paint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            _: Bounds<Pixels>,
            _: &mut (),
            _: &mut (),
            window: &mut Window,
            cx: &mut App,
        ) {
            self.button.paint(window, cx);
        }
    }
}
