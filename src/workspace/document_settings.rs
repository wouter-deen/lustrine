use gpui_kit::{
    App, AppContext as _, Context, Div, ElementId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        input::{InputEvent, InputState, NumberInput},
        label::Label,
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

use super::Workspace;
use crate::document::{FontSize, Length, Orientation, PageMargins, PaperSize, Settings, Template};

const PAGE_CONTROL_WIDTH: Pixels = px(144.);
const NUMBER_CONTROL_WIDTH: Pixels = px(112.);

const PRESETS: [(Template, &str); 4] = [
    (Template::A4, "A4"),
    (Template::Letter, "Letter"),
    (Template::Article, "Letter (1 in)"),
    (Template::Compact, "Compact"),
];
const PAPER_SIZES: [(PaperSize, &str); 3] = [
    (PaperSize::Letter, "Letter"),
    (PaperSize::A4, "A4"),
    (PaperSize::Compact, "Compact"),
];
const ORIENTATIONS: [(Orientation, &str); 2] = [
    (Orientation::Portrait, "Portrait"),
    (Orientation::Landscape, "Landscape"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum NumberField {
    Top,
    Bottom,
    Left,
    Right,
    MarginNoteWidth,
    BodySize,
}

impl NumberField {
    const MARGINS: [Self; 4] = [Self::Top, Self::Bottom, Self::Left, Self::Right];
    const ALL: [Self; 6] = [
        Self::Top,
        Self::Bottom,
        Self::Left,
        Self::Right,
        Self::MarginNoteWidth,
        Self::BodySize,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Top => "Top",
            Self::Bottom => "Bottom",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::MarginNoteWidth => "Note width",
            Self::BodySize => "Body size",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Top => "margin-top",
            Self::Bottom => "margin-bottom",
            Self::Left => "margin-left",
            Self::Right => "margin-right",
            Self::MarginNoteWidth => "margin-note-width",
            Self::BodySize => "font-size",
        }
    }

    fn value(self, settings: Settings) -> String {
        let layout = settings.page_layout();
        match self {
            Self::Top => layout.margins.top.in_cm(),
            Self::Bottom => layout.margins.bottom.in_cm(),
            Self::Left => layout.margins.left.in_cm(),
            Self::Right => layout.margins.right.in_cm(),
            Self::MarginNoteWidth => layout
                .margin_note_width
                .map_or_else(String::new, Length::in_cm),
            Self::BodySize => settings.font_size.in_points(),
        }
    }

    fn apply(self, settings: &mut Settings, value: &str, linked: bool) -> Result<(), String> {
        if self == Self::BodySize {
            settings.font_size = FontSize::from_points(value)
                .ok_or("Enter a body size from 6 to 36 pt (up to two decimal places).")?;
            return Ok(());
        }
        let mut layout = settings.page_layout();
        if self == Self::MarginNoteWidth && value.is_empty() {
            layout.margin_note_width = None;
        } else {
            let length = Length::from_cm(value)
                .ok_or("Enter a nonnegative length in cm (up to four decimal places).")?;
            if self == Self::MarginNoteWidth {
                layout.margin_note_width = Some(length);
            } else if linked {
                layout.margins = PageMargins::all(length);
            } else {
                match self {
                    Self::Top => layout.margins.top = length,
                    Self::Bottom => layout.margins.bottom = length,
                    Self::Left => layout.margins.left = length,
                    Self::Right => layout.margins.right = length,
                    _ => unreachable!(),
                }
            }
        }
        settings.set_page_layout(layout);
        Ok(())
    }
}

pub(super) struct SettingsPanel {
    inputs: [Entity<InputState>; NumberField::ALL.len()],
    _events: [Subscription; NumberField::ALL.len()],
    linked: bool,
    advanced: bool,
    error: Option<(Option<NumberField>, String)>,
}

impl SettingsPanel {
    pub(super) fn new(
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let inputs = NumberField::ALL.map(|field| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(field.value(settings))
                    .step(if field == NumberField::BodySize {
                        0.5
                    } else {
                        0.1
                    })
                    .placeholder(if field == NumberField::MarginNoteWidth {
                        "Auto"
                    } else {
                        ""
                    })
            })
        });
        let events = NumberField::ALL.map(|field| {
            cx.subscribe_in(
                &inputs[field as usize],
                window,
                move |view, input, event, window, cx| {
                    if &view.settings_panel.inputs[field as usize] != input {
                        return;
                    }
                    match event {
                        InputEvent::PressEnter { .. } => {
                            view.commit_number(field, false, window, cx)
                        }
                        InputEvent::Blur => view.commit_number(field, true, window, cx),
                        _ => {}
                    }
                },
            )
        });
        Self {
            inputs,
            _events: events,
            linked: false,
            advanced: false,
            error: None,
        }
    }

    pub(super) fn sync(
        &mut self,
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        self.error = None;
        for field in NumberField::ALL {
            self.sync_input(field, settings, window, cx);
        }
    }

    fn sync_input(
        &self,
        field: NumberField,
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let input = &self.inputs[field as usize];
        let value = field.value(settings);
        if input.read(cx).value().as_ref() != value {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    fn error_label(
        &self,
        cx: &Context<Workspace>,
        applies_to: impl FnOnce(Option<NumberField>) -> bool,
    ) -> Option<Div> {
        let (field, message) = self.error.as_ref()?;
        applies_to(*field).then(|| {
            div()
                .debug_selector(|| "document-settings-error".into())
                .text_sm()
                .text_color(cx.theme().danger)
                .child(message.clone())
        })
    }
}

impl Workspace {
    fn commit_number(
        &mut self,
        field: NumberField,
        on_blur: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = self.history.document().settings;
        let value = self.settings_panel.inputs[field as usize].read(cx).value();
        // Focusing and leaving a margin must not apply the link to the other sides.
        if value.as_ref() == field.value(settings) {
            if !on_blur
                && self
                    .settings_panel
                    .error
                    .as_ref()
                    .is_some_and(|(active, _)| *active == Some(field))
            {
                self.settings_panel.error = None;
                cx.notify();
            }
            return;
        }
        let mut updated = settings;
        if self.projects.edits_blocked() {
            self.settings_panel.sync_input(field, settings, window, cx);
        } else if let Err(message) = field
            .apply(&mut updated, &value, self.settings_panel.linked)
            .and_then(|()| updated.page_layout().validate())
        {
            self.settings_panel.error = Some((Some(field), message));
            if on_blur {
                self.settings_panel.sync_input(field, settings, window, cx);
            }
        } else {
            self.apply_settings(updated, window, cx);
            return;
        }
        cx.notify();
    }

    fn apply_settings(&mut self, settings: Settings, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(message) = settings.page_layout().validate() {
            self.settings_panel.error = Some((None, message));
        } else if !self.projects.edits_blocked() {
            if settings != self.history.document().settings {
                self.edit(|document| document.settings = settings, cx);
            }
            self.settings_panel
                .sync(self.history.document().settings, window, cx);
        }
        cx.notify();
    }

    pub(super) fn document_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.history.document().settings;
        let layout = settings.page_layout();
        let customized = settings.layout.is_some();
        let busy = self.projects.edits_blocked();
        let advanced = self.settings_panel.advanced;
        let page_layout = settings_card(
            "page-layout",
            "Page layout",
            "Start with a preset or choose the paper size and orientation independently.",
            cx,
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_4()
                .child(self.settings_menu(
                    "page-preset",
                    "Preset",
                    (!customized).then_some(settings.template),
                    PRESETS,
                    |settings, template| {
                        settings.template = template;
                        settings.layout = None;
                    },
                    cx,
                ))
                .child(self.settings_menu(
                    "paper-size",
                    "Paper size",
                    Some(layout.paper),
                    PAPER_SIZES,
                    |settings, paper| {
                        let mut layout = settings.page_layout();
                        layout.paper = paper;
                        settings.set_page_layout(layout);
                    },
                    cx,
                ))
                .child(self.settings_menu(
                    "page-orientation",
                    "Orientation",
                    Some(layout.orientation),
                    ORIENTATIONS,
                    |settings, orientation| {
                        let mut layout = settings.page_layout();
                        layout.orientation = orientation;
                        settings.set_page_layout(layout);
                    },
                    cx,
                )),
        )
        .when(customized, |card| {
            card.child(
                Button::new("reset-page-preset")
                    .debug_selector(|| "reset-page-preset".into())
                    .ghost()
                    .self_start()
                    .label("Reset to preset")
                    .disabled(busy)
                    .on_click(cx.listener(|view, _, window, cx| {
                        let mut settings = view.history.document().settings;
                        settings.layout = None;
                        view.apply_settings(settings, window, cx);
                    })),
            )
        })
        .children(self.settings_panel.error_label(cx, |field| field.is_none()));

        let margins = settings_card(
            "margins",
            "Margins",
            "Set the space between the body text and the paper edges.",
            cx,
        )
        .w(px(292.))
        .max_w_full()
        .flex_grow_1()
        .child(
            Checkbox::new("link-margins")
                .debug_selector(|| "link-margins".into())
                .label("Link margins")
                .tooltip("Apply the next margin edit to all four sides")
                .checked(self.settings_panel.linked)
                .disabled(busy)
                .on_change(cx.listener(|view, checked: &bool, _, cx| {
                    view.settings_panel.linked = *checked;
                    cx.notify();
                })),
        )
        .child(
            div()
                .max_w(px(256.))
                .flex()
                .flex_wrap()
                .gap_4()
                .children(NumberField::MARGINS.map(|field| self.number_control(field))),
        )
        .child(
            Button::new("advanced-layout")
                .debug_selector(|| "advanced-layout".into())
                .ghost()
                .compact()
                .self_start()
                .icon(if advanced {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .label(if advanced {
                    "Hide note width"
                } else {
                    "Show note width"
                })
                .on_click(cx.listener(|view, _, _, cx| {
                    view.settings_panel.advanced = !view.settings_panel.advanced;
                    cx.notify();
                })),
        )
        .when(advanced, |card| {
            card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.number_control(NumberField::MarginNoteWidth))
                    .child(settings_hint("Leave blank for the default note width.", cx)),
            )
        })
        .children(self.settings_panel.error_label(cx, |field| {
            field.is_some_and(|field| field != NumberField::BodySize)
        }));

        let typography = settings_card(
            "typography",
            "Typography",
            "Set the size of normal text (6–36 pt).",
            cx,
        )
        .w(px(216.))
        .max_w_full()
        .flex_grow_1()
        .child(self.number_control(NumberField::BodySize))
        .children(
            self.settings_panel
                .error_label(cx, |field| field == Some(NumberField::BodySize)),
        );

        div()
            .id("document-settings")
            .debug_selector(|| "document-settings".into())
            .flex_1()
            .w_full()
            .min_h_0()
            .min_w_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .w_full()
                    .max_w(px(840.))
                    .flex()
                    .flex_shrink_0()
                    .flex_col()
                    .gap_4()
                    .pb_4()
                    .child(page_layout)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_4()
                            .child(margins)
                            .child(typography),
                    )
                    .child(settings_hint(
                        "Press Return or leave a numeric field to apply it.",
                        cx,
                    ))
                    .child(
                        Button::new("open-document-details")
                            .debug_selector(|| "open-document-details".into())
                            .outline()
                            .self_start()
                            .icon(IconName::FileText)
                            .label("Document details…")
                            .tooltip("Edit the author and custom preamble")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_document_details(window, cx)
                            })),
                    ),
            )
    }

    fn number_control(&self, field: NumberField) -> impl IntoElement + use<> {
        let (unit, accessible) = match field {
            NumberField::BodySize => ("pt", "Body size in points"),
            NumberField::MarginNoteWidth => (
                "cm",
                "Margin-note width in centimeters (blank for automatic)",
            ),
            NumberField::Top => ("cm", "Top margin in centimeters"),
            NumberField::Bottom => ("cm", "Bottom margin in centimeters"),
            NumberField::Left => ("cm", "Left margin in centimeters"),
            NumberField::Right => ("cm", "Right margin in centimeters"),
        };
        settings_field(field.id(), field.label(), NUMBER_CONTROL_WIDTH).child(
            div().debug_selector(move || field.id().into()).child(
                NumberInput::new(&self.settings_panel.inputs[field as usize])
                    .accessibility_label(accessible)
                    .suffix(div().text_xs().child(unit))
                    .stepper(false)
                    .disabled(self.projects.edits_blocked()),
            ),
        )
    }

    fn settings_menu<T: Copy + PartialEq + 'static, const N: usize>(
        &self,
        id: &'static str,
        label: &'static str,
        current: Option<T>,
        options: [(T, &'static str); N],
        select: fn(&mut Settings, T),
        cx: &Context<Self>,
    ) -> impl IntoElement + use<T, N> {
        let value = options
            .iter()
            .find_map(|&(option, name)| (Some(option) == current).then_some(name))
            .unwrap_or("Customized");
        let weak = cx.entity().downgrade();
        settings_field(id, label, PAGE_CONTROL_WIDTH).child(
            Button::new(id)
                .debug_selector(move || id.into())
                .w_full()
                .outline()
                .label(value)
                .accessibility_label(format!("{label}: {value}"))
                .dropdown_caret(true)
                .disabled(self.projects.edits_blocked())
                .dropdown_menu(move |menu, _, _| {
                    options.into_iter().fold(menu, |menu, (option, name)| {
                        let workspace = weak.clone();
                        menu.item(
                            PopupMenuItem::new(name)
                                .checked(Some(option) == current)
                                .on_click(move |_, window, cx| {
                                    let _ = workspace.update(cx, |view, cx| {
                                        let mut settings = view.history.document().settings;
                                        select(&mut settings, option);
                                        view.apply_settings(settings, window, cx);
                                    });
                                }),
                        )
                    })
                }),
        )
    }
}

fn settings_card(
    id: &'static str,
    title: &'static str,
    description: &'static str,
    cx: &App,
) -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_4()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .p_4()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(settings_label(id, title).font_weight(FontWeight::SEMIBOLD))
                .child(settings_hint(description, cx)),
        )
}

fn settings_field(id: &'static str, label: &'static str, width: Pixels) -> Div {
    div()
        .w(width)
        .max_w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            settings_label(id, label)
                .text_sm()
                .font_weight(FontWeight::MEDIUM),
        )
}

fn settings_label(id: &'static str, text: &'static str) -> Label {
    // These helpers render multiple labels at the same call site under unkeyed parents.
    Label::new(text).id((ElementId::from(id), "label"))
}

fn settings_hint(text: &'static str, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use gpui::{Element as _, RenderOnce as _, Role, TestAppContext, accesskit};

    use super::*;

    #[gpui::test]
    fn settings_labels_have_distinct_accessibility_ids(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let mut ids = HashSet::new();
            let labels = [
                ("page-layout", "Page layout"),
                ("margins", "Margins"),
                ("typography", "Typography"),
                ("page-preset", "Preset"),
                ("paper-size", "Paper size"),
                ("page-orientation", "Orientation"),
            ];
            for (id, text) in labels
                .into_iter()
                .chain(NumberField::ALL.map(|field| (field.id(), field.label())))
            {
                let label = settings_label(id, text).render(window, cx).into_element();
                assert!(
                    ids.insert(label.id().expect("label ID")),
                    "duplicate ID for {text}"
                );
                assert_eq!(label.a11y_role(), Some(Role::Label));
                let mut node = accesskit::Node::new(Role::Label);
                label.write_a11y_info(&mut node);
                assert_eq!(node.value(), Some(text));
            }
        });
    }
}
