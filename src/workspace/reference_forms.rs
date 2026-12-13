use std::{cell::Cell, fmt::Write as _};

use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, WeakEntity, Window,
    component::{
        ActiveTheme as _, IndexPath, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{DialogEntrance, DialogFooter},
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        label::Label,
        select::{Select, SelectItem, SelectState},
    },
    div, px,
};

use super::Workspace;

type Submit =
    dyn Fn(&mut Workspace, String, &mut Window, &mut Context<Workspace>) -> Result<(), String>;

#[derive(Clone, Copy)]
struct ReferenceKind {
    label: &'static str,
    bibtex: &'static str,
}

impl SelectItem for ReferenceKind {
    type Value = &'static str;

    fn title(&self) -> SharedString {
        self.label.into()
    }

    fn value(&self) -> &Self::Value {
        &self.bibtex
    }
}

const KINDS: [ReferenceKind; 5] = [
    // Misc does not require publication details that this form doesn't collect.
    ReferenceKind {
        label: "Miscellaneous",
        bibtex: "misc",
    },
    ReferenceKind {
        label: "Journal article",
        bibtex: "article",
    },
    ReferenceKind {
        label: "Book",
        bibtex: "book",
    },
    ReferenceKind {
        label: "Conference paper",
        bibtex: "inproceedings",
    },
    ReferenceKind {
        label: "Technical report",
        bibtex: "techreport",
    },
];

struct ManualFields {
    key: Entity<InputState>,
    kind: Entity<SelectState<Vec<ReferenceKind>>>,
    title: Entity<TextareaState>,
    authors: Entity<TextareaState>,
    year: Entity<InputState>,
    doi: Entity<InputState>,
}

enum Fields {
    Manual(ManualFields),
    Doi(Entity<InputState>),
}

struct ReferenceForm {
    workspace: WeakEntity<Workspace>,
    fields: Fields,
    on_submit: Box<Submit>,
    error: Option<String>,
    _submit_on_enter: Option<Subscription>,
}

pub(super) fn open_manual_reference(
    window: &mut Window,
    cx: &mut Context<Workspace>,
    on_submit: impl Fn(
        &mut Workspace,
        String,
        &mut Window,
        &mut Context<Workspace>,
    ) -> Result<(), String>
    + 'static,
) {
    let fields = ManualFields {
        key: input("smith2024", window, cx),
        kind: cx.new(|cx| SelectState::new(KINDS.to_vec(), Some(IndexPath::new(0)), window, cx)),
        title: cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 3)),
        authors: cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 4)),
        year: input("YYYY", window, cx),
        doi: input("10.1234/example", window, cx),
    };
    open_form(Fields::Manual(fields), Box::new(on_submit), window, cx);
}

pub(super) fn open_doi_reference(
    window: &mut Window,
    cx: &mut Context<Workspace>,
    on_submit: impl Fn(
        &mut Workspace,
        String,
        &mut Window,
        &mut Context<Workspace>,
    ) -> Result<(), String>
    + 'static,
) {
    let doi = input("10.1234/example", window, cx);
    open_form(Fields::Doi(doi), Box::new(on_submit), window, cx);
}

fn input(placeholder: &'static str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

fn open_form(
    fields: Fields,
    on_submit: Box<Submit>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let (title, submit_label, focus) = match &fields {
        Fields::Manual(fields) => (
            "Add reference manually",
            "Add reference",
            fields.key.clone(),
        ),
        Fields::Doi(doi) => ("Add reference by DOI", "Look up DOI", doi.clone()),
    };
    let workspace = cx.entity().downgrade();
    let form = cx.new(|cx: &mut Context<ReferenceForm>| {
        let submit_on_enter = match &fields {
            Fields::Manual(_) => None,
            Fields::Doi(doi) => {
                Some(
                    cx.subscribe_in(doi, window, |form, _, event: &InputEvent, window, cx| {
                        if matches!(event, InputEvent::PressEnter { .. }) {
                            form.submit(window, cx);
                        }
                    }),
                )
            }
        };
        ReferenceForm {
            workspace,
            fields,
            on_submit,
            error: None,
            _submit_on_enter: submit_on_enter,
        }
    });
    let initial_focus = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            focus.focus_handle(cx).focus(window, cx);
        }
        let submit = form.downgrade();
        dialog
            .centered()
            .entrance(DialogEntrance::None)
            .overlay_closable(false)
            // Kit's default Confirm handler dismisses without running our submit button.
            .on_ok(|_, _, _| false)
            .title(title)
            .child(form.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel-reference-form")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("submit-reference-form")
                            .debug_selector(|| "submit-reference-form".into())
                            .primary()
                            .label(submit_label)
                            .on_click(move |_, window, cx| {
                                let _ = submit.update(cx, |form, cx| form.submit(window, cx));
                            }),
                    ),
            )
    });
}

impl ReferenceForm {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = match &self.fields {
            Fields::Manual(fields) => {
                let kind = fields
                    .kind
                    .read(cx)
                    .selected_value()
                    .copied()
                    .unwrap_or(KINDS[0].bibtex);
                manual_bibtex(
                    &fields.key.read(cx).value(),
                    kind,
                    &fields.title.read(cx).value(),
                    &fields.authors.read(cx).value(),
                    &fields.year.read(cx).value(),
                    &fields.doi.read(cx).value(),
                )
            }
            Fields::Doi(doi) => crate::doi::normalize(&doi.read(cx).value()),
        };
        let result = value.and_then(|value| {
            self.workspace
                .update(cx, |workspace, cx| {
                    (self.on_submit)(workspace, value, window, cx)
                })
                .map_err(|_| "The workspace is no longer available.".to_owned())?
        });
        match result {
            Ok(()) => window.close_dialog(cx),
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }
}

impl Render for ReferenceForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap_3();
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .id("reference-form-error")
                    .debug_selector(|| "reference-form-error".into())
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error.clone()),
            );
        }
        match &self.fields {
            Fields::Manual(fields) => body
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            field(
                                "Citation key",
                                Input::new(&fields.key).aria_label("Citation key"),
                            )
                            .flex_1()
                            .min_w_0(),
                        )
                        .child(
                            field(
                                "Type",
                                Select::new(&fields.kind).accessibility_label("Reference type"),
                            )
                            .flex_1()
                            .min_w_0(),
                        ),
                )
                .child(field(
                    "Title",
                    Textarea::new(&fields.title).aria_label("Title"),
                ))
                .child(field(
                    "Authors (one per line)",
                    Textarea::new(&fields.authors).aria_label("Authors, one per line"),
                ))
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            field("Year", Input::new(&fields.year).aria_label("Year")).w(px(90.)),
                        )
                        .child(
                            field(
                                "DOI (optional)",
                                Input::new(&fields.doi).aria_label("DOI, optional"),
                            )
                            .flex_1()
                            .min_w_0(),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Titles and names are treated as plain text, not LaTeX."),
                ),
            Fields::Doi(doi) => body
                .child(field(
                    "DOI or doi.org URL",
                    Input::new(doi).aria_label("DOI or doi.org URL"),
                ))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Looking up this reference sends the DOI to Crossref or DataCite if it isn’t saved locally."),
                ),
        }
    }
}

fn field(label: &'static str, control: impl IntoElement) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .text_sm()
        .child(Label::new(label))
        .child(control)
}

fn manual_bibtex(
    key: &str,
    kind: &str,
    title: &str,
    authors: &str,
    year: &str,
    doi: &str,
) -> Result<String, String> {
    let key = key.trim();
    // Keep generated keys compatible with the citation picker and safe inside a TeX argument.
    if key.is_empty()
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_:./+".contains(&byte))
    {
        return Err("Enter a citation key using letters A–Z, digits, or - _ : . / +.".into());
    }
    if !KINDS.iter().any(|option| option.bibtex == kind) {
        return Err("Choose a reference type.".into());
    }
    let title = plain_text(title);
    if title.is_empty() {
        return Err("Enter a title.".into());
    }
    let authors: Vec<_> = authors
        .split(['\r', '\n', '\u{2028}', '\u{2029}'])
        .map(plain_text)
        .filter(|name| !name.is_empty())
        .map(|name| {
            let escaped = escape_tex(&name);
            // BibTeX uses `and` as a separator at brace depth zero. Inside a
            // single author line it is part of the name (e.g. a corporation).
            if name.split(' ').any(|word| word.eq_ignore_ascii_case("and")) {
                format!("{{{escaped}}}")
            } else {
                escaped
            }
        })
        .collect();
    if authors.is_empty() {
        return Err("Enter at least one author.".into());
    }
    let year = year.trim();
    if year.len() != 4 || !year.bytes().all(|byte| byte.is_ascii_digit()) || year == "0000" {
        return Err("Enter a four-digit year, such as 2024.".into());
    }

    let title = escape_tex(&title);
    let authors = authors.join(" and ");
    let mut entry = format!(
        "@{kind}{{{key},\n  title = {{{title}}},\n  author = {{{authors}}},\n  year = {{{year}}},\n"
    );
    if !doi.trim().is_empty() {
        // DOI is a verbatim BibLaTeX field; normalize validates its delimiters.
        writeln!(entry, "  doi = {{{}}},", crate::doi::normalize(doi)?).unwrap();
    }
    entry.push_str("}\n");
    Ok(entry)
}

fn plain_text(input: &str) -> String {
    input
        .split(|ch: char| ch.is_whitespace() || ch.is_control())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn escape_tex(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        escaped.push_str(match ch {
            '\\' => r"\textbackslash{}",
            '{' => r"\textbraceleft{}",
            '}' => r"\textbraceright{}",
            '~' => r"\textasciitilde{}",
            '^' => r"\textasciicircum{}",
            '<' => r"\textless{}",
            '>' => r"\textgreater{}",
            '#' => r"\#",
            '$' => r"\$",
            '%' => r"\%",
            '&' => r"\&",
            '_' => r"\_",
            _ => {
                escaped.push(ch);
                continue;
            }
        });
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_entry_escapes_text_and_joins_author_lines() {
        let entry = manual_bibtex(
            " Smith:2024-1_2/a.b+c ",
            "misc",
            " Cost & {Benefit}\r\n  50% of $5_000 #1 \\TeX ^~ <>\n}@misc{injected, ",
            " García, Ana\r\n\r\nScience and Research & Co.\nLee, Pat ",
            " 2024 ",
            "https://doi.org/10.1234/EXAMPLE%5F1?from=link",
        )
        .unwrap();
        let parsed = crate::bibtex::parse(&entry).unwrap();
        assert_eq!(parsed.len(), 1);
        let record = &parsed[0];
        assert_eq!(record.range, 0..entry.trim_end().len());
        assert_eq!(record.key, "Smith:2024-1_2/a.b+c");
        assert_eq!(record.kind, "misc");
        assert_eq!(record.year, "2024");
        assert_eq!(
            record.author,
            r"García, Ana and {Science and Research \& Co.} and Lee, Pat"
        );
        assert_eq!(
            record.title,
            r"Cost \& \textbraceleft{}Benefit\textbraceright{} 50\% of \$5\_000 \#1 \textbackslash{}TeX \textasciicircum{}\textasciitilde{} \textless{}\textgreater{} \textbraceright{}@misc\textbraceleft{}injected,"
        );
        assert!(entry.contains("  doi = {10.1234/example_1},\n"));
    }

    #[test]
    fn manual_entry_rejects_invalid_fields_and_omits_blank_doi() {
        let build = |key, kind, title, authors, year, doi| {
            manual_bibtex(key, kind, title, authors, year, doi)
        };
        for (fields, field_name) in [
            (
                ("bad\nkey", "misc", "Title", "Author", "2024", ""),
                "citation key",
            ),
            (
                ("key", "preamble", "Title", "Author", "2024", ""),
                "reference type",
            ),
            (("key", "misc", " \n", "Author", "2024", ""), "title"),
            (("key", "misc", "Title", "\r\n ", "2024", ""), "author"),
            (("key", "misc", "Title", "Author", "0000", ""), "year"),
            (
                ("key", "misc", "Title", "Author", "2024", "10.1234/bad}"),
                "DOI",
            ),
        ] {
            let (key, kind, title, authors, year, doi) = fields;
            assert!(
                build(key, kind, title, authors, year, doi)
                    .unwrap_err()
                    .contains(field_name)
            );
        }
        let entry = build("key", "book", "Title", "Author", "2024", " \t").unwrap();
        assert!(!entry.contains("doi ="));
        assert_eq!(crate::bibtex::parse(&entry).unwrap()[0].kind, "book");
    }
}
