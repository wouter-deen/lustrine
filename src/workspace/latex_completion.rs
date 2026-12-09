use std::{cell::RefCell, collections::HashSet, ops::Range, rc::Rc};

use gpui_kit::{
    App, Result, Task, Window,
    base::input::{CompletionProvider, InputEdit, Rope, RopeExt},
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, TextEdit,
};

use tokio::sync::watch;

use super::{
    latex_catalog::{Catalog, InstalledCatalog, MAX_NAME_LEN},
    latex_symbols::{control_letter, environment_end, environment_letter},
};

// Common LaTeX and amsmath commands, with frequent choices first.
#[rustfmt::skip]
const COMMANDS: &[&str] = &[
    "frac", "sqrt", "text", "textbf", "textit", "emph", "begin", "end", "item", "label",
    "ref", "eqref", "pageref", "cite", "footnote", "caption", "centering", "underline", "dots",
    "quad", "qquad",
    // Greek letters
    "alpha", "beta", "gamma", "delta", "epsilon", "varepsilon", "zeta", "eta", "theta", "vartheta",
    "iota", "kappa", "lambda", "mu", "nu", "xi", "pi", "varpi", "rho", "sigma", "tau", "upsilon",
    "phi", "varphi", "chi", "psi", "omega", "Gamma", "Delta", "Theta", "Lambda", "Xi", "Pi", "Sigma",
    "Upsilon", "Phi", "Psi", "Omega",
    // Operators, relations, arrows, and delimiters
    "sum", "prod", "int", "iint", "oint", "lim", "log", "ln", "sin", "cos", "tan", "exp", "min",
    "max", "gcd", "det", "infty", "partial", "nabla", "cdot", "times", "div", "pm", "mp", "neq",
    "leq", "geq", "approx", "equiv", "in", "notin", "subset", "subseteq", "cup", "cap", "forall",
    "exists", "leftarrow", "rightarrow", "leftrightarrow", "Leftarrow", "Rightarrow", "Leftrightarrow",
    "to", "mapsto", "left", "right", "langle", "rangle", "lvert", "rvert", "ldots", "cdots",
    // Accents and formatting
    "vec", "hat", "bar", "tilde", "overline", "underbrace", "overbrace", "binom", "boxed", "dfrac",
    "tfrac", "operatorname", "mathrm", "mathbf", "mathit", "mathsf", "mathcal", "mathbb",
];

#[rustfmt::skip]
const ENVIRONMENTS: &[&str] = &[
    "equation", "equation*", "align", "align*", "aligned", "gather", "gather*", "multline",
    "multline*", "split", "cases", "matrix", "pmatrix", "bmatrix", "Bmatrix", "vmatrix", "Vmatrix",
    "smallmatrix", "itemize", "enumerate", "description", "tabular", "table", "figure", "center",
    "quote", "quotation", "verbatim",
];

#[derive(Clone)]
pub(super) struct LatexCompletion {
    project: Rc<RefCell<Catalog>>,
    project_pending: watch::Sender<bool>,
    pub(super) installed: InstalledCatalog,
}

impl LatexCompletion {
    pub(super) fn new(installed: InstalledCatalog) -> Self {
        Self {
            project: Rc::default(),
            project_pending: watch::channel(false).0,
            installed,
        }
    }

    pub(super) fn mark_project_pending(&self) {
        self.project_pending.send_replace(true);
    }

    pub(super) fn set_project(&self, catalog: Catalog) {
        *self.project.borrow_mut() = catalog;
        self.project_pending.send_replace(false);
    }

    fn items(&self, text: &Rope, cursor: usize, invoked: bool) -> Vec<CompletionItem> {
        items(
            text,
            cursor,
            &self.project.borrow(),
            self.installed.get(),
            invoked,
        )
    }
}

impl CompletionProvider for LatexCompletion {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let invoked = trigger.trigger_kind == CompletionTriggerKind::INVOKED;
        let items = self.items(text, offset, invoked);
        if !items.is_empty()
            || !*self.project_pending.borrow()
            || prefix_start(text, offset).is_none()
        {
            return Task::ready(Ok(CompletionResponse::Array(items)));
        }
        // A newly declared macro may not be indexed yet. Kit cancels this request
        // when the caret moves, the text changes, or the user dismisses the menu.
        let mut pending = self.project_pending.subscribe();
        let (completion, text) = (self.clone(), text.clone());
        cx.spawn(async move |_| {
            pending.wait_for(|pending| !*pending).await?;
            Ok(CompletionResponse::Array(
                completion.items(&text, offset, invoked),
            ))
        })
    }

    fn is_completion_trigger(&self, _: usize, inserted: &str, _: &mut App) -> bool {
        let mut chars = inserted.chars();
        let Some(ch) = chars.next() else { return false };
        chars.next().is_none() && (environment_letter(ch) || matches!(ch, '\\' | '{'))
    }
}

enum Target {
    Command,
    Begin { slash: usize, line_start: usize },
    End,
}

fn argument_groups(name: &str) -> usize {
    match name {
        "frac" | "dfrac" | "tfrac" | "binom" => 2,
        "begin" | "end" | "sqrt" | "text" | "textbf" | "textit" | "emph" | "label" | "ref"
        | "eqref" | "pageref" | "cite" | "footnote" | "caption" | "underline" | "vec" | "hat"
        | "bar" | "tilde" | "overline" | "underbrace" | "boxed" | "operatorname" | "mathrm"
        | "mathbf" | "mathit" | "mathsf" | "mathcal" | "mathbb" => 1,
        _ => 0,
    }
}

fn environment_command(name: &str) -> bool {
    matches!(name, "begin" | "end")
}

fn items(
    text: &Rope,
    cursor: usize,
    project: &Catalog,
    installed: Option<&Catalog>,
    invoked: bool,
) -> Vec<CompletionItem> {
    let Some((start, target)) = prefix_start(text, cursor) else {
        return Vec::new();
    };
    let environment = !matches!(target, Target::Command);
    let prefix = text.slice(start..cursor).to_string();
    let internal = prefix.contains(['@', '_', ':']);
    let end = cursor
        + text
            .chars_at(cursor)
            .take_while(|&ch| {
                if environment {
                    environment_letter(ch)
                } else {
                    ch.is_ascii_alphabetic() || (internal && control_letter(ch))
                }
            })
            .count();
    let has_closer = environment && text.char_at(end) == Some('}');
    let builtins = if environment { ENVIRONMENTS } else { COMMANDS };
    let project_names = project.names(environment);
    let installed = installed.map(|catalog| catalog.names(environment));
    let argument_start = if environment {
        end
    } else {
        end + text
            .chars_at(end)
            .take_while(|ch| matches!(ch, ' ' | '\t'))
            .count()
    };
    let argument_opener = text.char_at(argument_start);
    let whole_token = cursor == end
        && match target {
            Target::Command => !environment_command(&prefix) || argument_opener == Some('{'),
            Target::Begin { .. } => false,
            Target::End => has_closer,
        };
    // Let Enter behave normally after typing a complete token, except when
    // accepting it still adds the argument braces or the environment body.
    if !invoked
        && whole_token
        && (builtins.contains(&prefix.as_str()) || project_names.contains_key(&prefix))
    {
        return Vec::new();
    }

    let edit = if environment {
        start..end + usize::from(has_closer)
    } else {
        start - 1..end
    };
    let range = edit_range(text, &edit);
    let closing_name = match target {
        Target::Begin { slash, .. } => {
            let source = text.to_string();
            environment_end(&source, slash)
                .map(|name| (edit_range(text, &name), source[name].to_owned()))
        }
        _ => None,
    };
    let indent: String = match target {
        Target::Begin { line_start, .. } if closing_name.is_none() => text
            .chars_at(line_start)
            .take_while(|ch| matches!(ch, ' ' | '\t'))
            .collect(),
        _ => String::new(),
    };
    let project = project_names
        .range(prefix.clone()..)
        .take_while(|(name, _)| name.starts_with(&prefix));
    let installed = installed
        .into_iter()
        .flat_map(|names| names.range(prefix.clone()..))
        .take_while(|(name, _)| name.starts_with(&prefix));
    let fallback = builtins
        .iter()
        .copied()
        .filter(|name| name.starts_with(&prefix));
    let mut seen = HashSet::new();
    project
        .map(|(name, origin)| (name.as_str(), origin.as_deref()))
        .chain(fallback.map(|name| (name, environment.then_some("Environment"))))
        .chain(installed.map(|(name, origin)| (name.as_str(), origin.as_deref())))
        .filter(|(name, _)| (!whole_token || *name != prefix) && seen.insert(*name))
        .take(100)
        .map(|(name, origin)| {
            let mut range = range;
            let mut additional_text_edits = None;
            let (label, new_text, filter_text, caret) = match target {
                Target::Begin { .. } => {
                    let mut replacement = format!("{name}}}");
                    if let Some((closing_range, old_name)) = &closing_name {
                        if old_name != name {
                            additional_text_edits = Some(vec![TextEdit {
                                range: *closing_range,
                                new_text: name.to_owned(),
                            }]);
                        }
                    } else {
                        replacement.push_str(&format!("\n{indent}    "));
                    }
                    let caret = replacement.len();
                    if closing_name.is_none() {
                        replacement.push_str(&format!("\n{indent}\\end{{{name}}}"));
                    }
                    (name.to_owned(), replacement, prefix.clone(), Some(caret))
                }
                Target::End => (name.to_owned(), format!("{name}}}"), prefix.clone(), None),
                Target::Command => {
                    let command = format!("\\{name}");
                    let groups = argument_groups(name);
                    let (new_text, caret) =
                        if environment_command(name) && argument_opener == Some('{') {
                            range.end = text.offset_to_position(argument_start + 1);
                            let replacement =
                                format!("{command}{}", text.slice(end..argument_start + 1));
                            let caret = replacement.len();
                            (replacement, Some(caret))
                        } else if groups != 0
                            && (environment_command(name) || !project_names.contains_key(name))
                            && !matches!(argument_opener, Some('{' | '[' | '*'))
                        {
                            (
                                format!("{command}{}", "{}".repeat(groups)),
                                Some(command.len() + 1),
                            )
                        } else {
                            (command.clone(), None)
                        };
                    (command, new_text, format!("\\{prefix}"), caret)
                }
            };
            CompletionItem {
                label,
                detail: origin.map(str::to_owned),
                filter_text: Some(filter_text),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text })),
                data: caret.map(serde_json::Value::from),
                additional_text_edits,
                ..Default::default()
            }
        })
        .collect()
}

// Use Kit's position conversion so edits round-trip after Unicode text.
fn edit_range(text: &Rope, bytes: &Range<usize>) -> lsp_types::Range {
    lsp_types::Range::new(
        text.offset_to_position(bytes.start),
        text.offset_to_position(bytes.end),
    )
}

pub(super) struct AcceptedCompletion {
    pub caret: usize,
    pub show_environments: bool,
    pub closing_edit: Option<TextEdit>,
}

// Kit 0.11 only applies the primary edit as plain text. Match it against the
// menu so both keyboard and mouse acceptance get the caret and secondary edit.
pub(super) fn accepted_completion(
    items: &[CompletionItem],
    edit: &InputEdit,
    snapshot: &Rope,
    previous: &str,
) -> Option<AcceptedCompletion> {
    let inserted = edit.start_byte..edit.new_end_byte;
    if inserted.len() < 2 {
        return None;
    }
    items.iter().find_map(|item| {
        let caret = item.data.as_ref()?.as_u64()? as usize;
        let Some(CompletionTextEdit::Edit(replacement)) = &item.text_edit else {
            return None;
        };
        if replacement.new_text.len() != inserted.len()
            || !snapshot
                .slice(inserted.clone())
                .bytes()
                .eq(replacement.new_text.bytes())
        {
            return None;
        }
        let removed = previous.get(edit.start_byte..edit.old_end_byte)?;
        let start = snapshot.offset_to_position(edit.start_byte);
        let end =
            lsp_types::Position::new(start.line, start.character + removed.chars().count() as u32);
        if replacement.range != lsp_types::Range::new(start, end) || removed.contains('\n') {
            return None;
        }
        Some(AcceptedCompletion {
            caret: edit.start_byte + caret,
            show_environments: item
                .label
                .strip_prefix('\\')
                .is_some_and(environment_command),
            closing_edit: rebase_closing_edit(item, edit, snapshot, previous),
        })
    })
}

fn rebase_closing_edit(
    item: &CompletionItem,
    primary: &InputEdit,
    snapshot: &Rope,
    previous: &str,
) -> Option<TextEdit> {
    let [closing_edit] = item.additional_text_edits.as_deref()? else {
        return None;
    };
    let (_, Target::Begin { slash, .. }) = prefix_start(snapshot, primary.start_byte)? else {
        return None;
    };
    // Recheck the pair against the pre-edit source; Kit retains the last menu
    // items even after dismissal, and their closing ranges could be stale.
    let original = environment_end(previous, slash)?;
    if edit_range(&Rope::from(previous), &original) != closing_edit.range {
        return None;
    }
    let start = primary.new_end_byte + original.start.checked_sub(primary.old_end_byte)?;
    let bytes = start..start + original.len();
    Some(TextEdit {
        range: edit_range(snapshot, &bytes),
        new_text: closing_edit.new_text.clone(),
    })
}

fn prefix_start(text: &Rope, cursor: usize) -> Option<(usize, Target)> {
    let before = text.chars_at(cursor).reversed();
    let name_len = |valid: fn(char) -> bool| {
        before
            .clone()
            .take_while(|&ch| valid(ch))
            .take(MAX_NAME_LEN + 1)
            .count()
    };
    let env_len = name_len(environment_letter);
    let command_len = name_len(control_letter);
    let env_start = cursor - env_len;
    let name_len = if env_start
        .checked_sub(1)
        .and_then(|offset| text.char_at(offset))
        == Some('{')
    {
        env_len
    } else {
        command_len
    };
    if name_len > MAX_NAME_LEN {
        return None;
    }
    let start = cursor - name_len;
    let delimiter = start.checked_sub(1)?;
    let (slash, argument) = match text.char_at(delimiter)? {
        '\\' => (delimiter, None),
        '{' => {
            let spaces = text
                .chars_at(delimiter)
                .reversed()
                .take_while(|ch| matches!(ch, ' ' | '\t'))
                .count();
            let end = delimiter - spaces;
            ["\\begin", "\\end"].into_iter().find_map(|command| {
                let left = end.checked_sub(command.len())?;
                (text.is_char_boundary(left) && text.slice(left..end).bytes().eq(command.bytes()))
                    .then_some((left, Some(command)))
            })?
        }
        _ => return None,
    };

    if text
        .chars_at(slash)
        .reversed()
        .take_while(|ch| *ch == '\\')
        .count()
        % 2
        == 1
    {
        return None;
    }

    let line_start = text.line_start_offset(text.offset_to_point(slash).row);
    let target = match argument {
        Some(r"\begin") => Target::Begin { slash, line_start },
        Some(_) => Target::End,
        None => Target::Command,
    };
    (!in_comment(text, line_start..slash)).then_some((start, target))
}

fn in_comment(text: &Rope, range: Range<usize>) -> bool {
    let mut escaped = false;
    for byte in text.slice(range).bytes() {
        if byte == b'%' && !escaped {
            return true;
        }
        escaped = byte == b'\\' && !escaped;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{items as catalog_items, *};

    fn items(text: &Rope, cursor: usize) -> Vec<CompletionItem> {
        catalog_items(text, cursor, &Catalog::default(), None, false)
    }

    fn apply(source: &str, cursor: usize, label: &str) -> String {
        let mut text = Rope::from(source);
        let item = items(&text, cursor)
            .into_iter()
            .find(|item| item.label == label)
            .expect("matching suggestion");
        let Some(CompletionTextEdit::Edit(edit)) = item.text_edit else {
            panic!("expected a replacement edit");
        };
        for extra in item
            .additional_text_edits
            .unwrap_or_default()
            .into_iter()
            .rev()
        {
            let start = text.position_to_offset(&extra.range.start);
            let end = text.position_to_offset(&extra.range.end);
            text.replace(start..end, &extra.new_text);
        }
        let start = text.position_to_offset(&edit.range.start);
        let end = text.position_to_offset(&edit.range.end);
        text.replace(start..end, &edit.new_text);
        text.to_string()
    }

    #[test]
    fn completes_case_sensitive_commands_and_replaces_the_whole_partial_name() {
        let prefix = "First line\n🦀 café $\\Ga";
        assert_eq!(
            apply(&format!("{prefix}x + y$"), prefix.len(), r"\Gamma"),
            "First line\n🦀 café $\\Gamma + y$"
        );
        let text = Rope::from(r"\ga");
        assert_eq!(items(&text, 3)[0].label, r"\gamma");
    }

    #[test]
    fn adds_braces_to_begin_unless_the_argument_already_exists() {
        assert_eq!(apply(r"\beg", 4, r"\begin"), r"\begin{}");
        assert_eq!(apply(r"\begin", 6, r"\begin"), r"\begin{}");
        assert_eq!(apply(r"\beg {align}", 4, r"\begin"), r"\begin {align}");
    }

    #[test]
    fn supplies_only_known_mandatory_groups_and_leaves_existing_arguments() {
        for (prefix, name, expected) in [
            (r"\fr", r"\frac", r"\frac{}{}"),
            (r"\sq", r"\sqrt", r"\sqrt{}"),
            (r"\en", r"\end", r"\end{}"),
            (r"\tex", r"\textbf", r"\textbf{}"),
            (r"\alp", r"\alpha", r"\alpha"),
            (r"\ite", r"\item", r"\item"),
            (r"\lef", r"\left", r"\left"),
        ] {
            assert_eq!(apply(prefix, prefix.len(), name), expected);
        }
        assert_eq!(apply(r"\fr {a}{b}", 3, r"\frac"), r"\frac {a}{b}");
        assert_eq!(apply(r"\sq[3]{x}", 3, r"\sqrt"), r"\sqrt[3]{x}");
        assert_eq!(
            apply(r"\oper*{op}", 5, r"\operatorname"),
            r"\operatorname*{op}"
        );
    }

    #[test]
    fn does_not_guess_arguments_for_project_redefinitions() {
        let project = Catalog::project(vec![(
            r"\renewcommand{\textbf}{bold}".into(),
            "Custom preamble",
        )]);
        let item = catalog_items(&Rope::from(r"\textb"), 6, &project, None, false).remove(0);
        let Some(CompletionTextEdit::Edit(edit)) = item.text_edit else {
            panic!("expected a replacement edit")
        };
        assert_eq!(edit.new_text, r"\textbf");
        assert!(item.data.is_none());
    }

    #[test]
    fn renames_the_closer_without_touching_nested_or_literal_content() {
        let prefix = r"\begin{des";
        let body = concat!(
            "[h]\n",
            r"\verb|\end{fake}|",
            "\n",
            r"\begin{verbatim}",
            "\n",
            r"\begin{fake}\end{fake}",
            "\n",
            r"\end{verbatim}",
            "\n",
            r"\begin{aligned} x \end{aligned}",
            "\n",
            r"% \end{fake}",
            "\n",
        );
        assert_eq!(
            apply(
                &format!("{prefix}}}{body}\\end {{equation}}"),
                prefix.len(),
                "description"
            ),
            format!("\\begin{{description}}{body}\\end {{description}}")
        );
        assert_eq!(
            apply(
                "\\begin{des\nbody\\end{equation}",
                prefix.len(),
                "description"
            ),
            "\\begin{description}\nbody\\end{description}"
        );
    }

    #[test]
    fn inserts_a_new_nested_closer_without_stealing_the_parent_closer() {
        let prefix = "\\begin{equation}\n  \\begin{equation";
        assert_eq!(
            apply(
                &format!("{prefix}}}\n\\end{{equation}}"),
                prefix.len(),
                "equation*"
            ),
            "\\begin{equation}\n  \\begin{equation*}\n      \n  \\end{equation*}\n\\end{equation}"
        );
        let prefix = "\\begin{description}\n  \\begin{equa";
        assert_eq!(
            apply(
                &format!("{prefix}}}\n\\end{{description}}\n\\end{{description}}"),
                prefix.len(),
                "equation"
            ),
            "\\begin{description}\n  \\begin{equation}\n\\end{equation}\n\\end{description}"
        );
    }

    #[test]
    fn completes_begin_with_a_matching_end_and_preserves_surrounding_text() {
        let prefix = r"\begin{al";
        assert_eq!(
            apply(&format!("{prefix}}}x"), prefix.len(), "align*"),
            "\\begin{align*}\n    \n\\end{align*}x"
        );
        let prefix = "First line\n  \\begin {align";
        assert_eq!(
            apply(&format!("{prefix}}}\nNext line"), prefix.len(), "align"),
            "First line\n  \\begin {align}\n      \n  \\end{align}\nNext line"
        );
    }

    #[test]
    fn completes_end_without_inserting_another_environment() {
        let prefix = r"\end{equa";
        assert_eq!(apply(prefix, prefix.len(), "equation"), r"\end{equation}");
        assert_eq!(
            apply(r"\end{equa}", prefix.len(), "equation"),
            r"\end{equation}"
        );
    }

    #[test]
    fn merges_and_labels_catalog_matches_without_duplicate_names() {
        let project = Catalog::project(vec![(r"\def\myProject{}".into(), "Custom preamble")]);
        let installed = Catalog::project(vec![(
            r"\def\my{} \def\myProject{} \def\myPackage{}".into(),
            "example",
        )]);
        let text = Rope::from(r"\my");
        let suggestions = catalog_items(&text, 3, &project, Some(&installed), false);
        let labels = suggestions
            .iter()
            .map(|item| (item.label.as_str(), item.detail.as_deref()))
            .collect::<Vec<_>>();
        assert_eq!(
            labels,
            [
                (r"\myProject", Some("Custom preamble")),
                (r"\myPackage", Some("example"))
            ]
        );
    }

    #[test]
    fn hides_the_completed_installed_command_but_keeps_longer_matches() {
        let project = Catalog::default();
        let installed = Catalog::project(vec![(
            r"\def\newpage{} \def\newpagea{} \def\newpageafter{}".into(),
            "example",
        )]);
        let labels = |prefix: &str| {
            catalog_items(
                &Rope::from(prefix),
                prefix.len(),
                &project,
                Some(&installed),
                false,
            )
            .into_iter()
            .map(|item| item.label)
            .collect::<Vec<_>>()
        };
        assert_eq!(
            labels(r"\newpag"),
            [r"\newpage", r"\newpagea", r"\newpageafter"]
        );
        assert_eq!(labels(r"\newpage"), [r"\newpagea", r"\newpageafter"]);
    }

    #[test]
    fn ignores_plain_text_unknown_commands_comments_and_escaped_backslashes() {
        for source in [
            "frac",
            r"\zz",
            r"\alpha",
            r"% \fr",
            r"\\% \fr",
            r"\\fr",
            r"\\begin{al",
            "ééé\\{al",
            r"\begin{align}",
        ] {
            assert!(
                items(&Rope::from(source), source.len()).is_empty(),
                "{source}"
            );
        }
        for source in [r"\% \fr", r"\\\fr", "% comment\n\\fr"] {
            assert_eq!(items(&Rope::from(source), source.len())[0].label, r"\frac");
        }
    }
}
