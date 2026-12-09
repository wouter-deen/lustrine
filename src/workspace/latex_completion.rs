use std::{cell::RefCell, collections::HashSet, ops::Range, rc::Rc};

use gpui_kit::{
    App, Result, Task, Window,
    base::input::{CompletionProvider, Rope, RopeExt},
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, TextEdit,
};

use tokio::sync::watch;

use super::{
    latex_catalog::{Catalog, InstalledCatalog, MAX_NAME_LEN},
    latex_symbols::{control_letter, environment_letter},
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

fn items(
    text: &Rope,
    cursor: usize,
    project: &Catalog,
    installed: Option<&Catalog>,
    invoked: bool,
) -> Vec<CompletionItem> {
    let Some((start, environment)) = prefix_start(text, cursor) else {
        return Vec::new();
    };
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
    let project = project.names(environment);
    let installed = installed.map(|catalog| catalog.names(environment));
    let whole_token = cursor == end && (!environment || has_closer);
    // Let Enter behave normally after typing a known complete command. An
    // explicit re-query (including Backspace in the menu) still offers longer names.
    if !invoked
        && whole_token
        && (builtins.contains(&prefix.as_str()) || project.contains_key(&prefix))
    {
        return Vec::new();
    }

    let edit = if environment {
        start..end + usize::from(has_closer)
    } else {
        start - 1..end
    };
    // Use Kit's position conversion so the edit round-trips after Unicode text.
    let range = lsp_types::Range::new(
        text.offset_to_position(edit.start),
        text.offset_to_position(edit.end),
    );
    let project = project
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
            let (label, new_text, filter_text) = if environment {
                (name.to_string(), format!("{name}}}"), prefix.clone())
            } else {
                let command = format!("\\{name}");
                (command.clone(), command, format!("\\{prefix}"))
            };
            CompletionItem {
                label,
                detail: origin.map(str::to_owned),
                filter_text: Some(filter_text),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text })),
                ..Default::default()
            }
        })
        .collect()
}

fn prefix_start(text: &Rope, cursor: usize) -> Option<(usize, bool)> {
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
    let (slash, environment) = match text.char_at(delimiter)? {
        '\\' => (delimiter, false),
        '{' => {
            let spaces = text
                .chars_at(delimiter)
                .reversed()
                .take_while(|ch| matches!(ch, ' ' | '\t'))
                .count();
            let end = delimiter - spaces;
            let command = ["\\begin", "\\end"].into_iter().find_map(|command| {
                let left = end.checked_sub(command.len())?;
                (text.is_char_boundary(left) && text.slice(left..end).bytes().eq(command.bytes()))
                    .then_some(left)
            })?;
            (command, true)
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
    (!in_comment(text, line_start..slash)).then_some((start, environment))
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
    fn completes_environment_names_with_exactly_one_closing_brace() {
        let prefix = r"\begin{al";
        assert_eq!(
            apply(&format!("{prefix}}}x"), prefix.len(), "align*"),
            r"\begin{align*}x"
        );
        let prefix = r"\end{equa";
        assert_eq!(apply(prefix, prefix.len(), "equation"), r"\end{equation}");
        let prefix = r"\begin {al";
        assert_eq!(apply(prefix, prefix.len(), "align"), r"\begin {align}");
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
