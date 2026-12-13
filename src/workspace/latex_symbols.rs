//! Best-effort LaTeX source analysis for completion, not a TeX interpreter.
//! Uses fixed token rules and does not resolve expansion, conditionals, or scope.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SymbolKind {
    Command,
    Primitive,
    Environment,
}

/// Emit literal names (without a leading backslash) in source order. The caller
/// can deduplicate or rank them; even a declaration in an inactive branch can match.
pub(super) fn declarations(
    source: &str,
    include_internal: bool,
    mut emit: impl FnMut(SymbolKind, &str),
) {
    let mut cursor = Cursor { rest: source };
    let mut expand_after = false;
    while let Some(token) = cursor.next() {
        let expanded = std::mem::replace(&mut expand_after, token == Token::Control("expandafter"));
        let Token::Control(control) = token else {
            continue;
        };
        match control {
            "verb" => cursor.skip_verb(),
            "begin" => cursor.skip_literal_environment(),
            "string" | "meaning" => {
                cursor.next();
            }
            "detokenize" => cursor.groups(1),
            _ => {
                let Some((kind, name)) = declaration(control, expanded, &mut cursor) else {
                    continue;
                };
                let command = kind != SymbolKind::Environment;
                let internal = name.contains('@') || (command && name.contains(['_', ':']));
                if (include_internal || !internal) && (!command || name.chars().all(control_letter))
                {
                    emit(kind, name);
                }
            }
        }
    }
}

/// Report literal inputs for attribution against the files already found in the
/// installed search tree. This does not resolve or read any referenced path.
pub(super) fn literal_inputs(source: &str, mut emit: impl FnMut(&str)) {
    fn filename_char(ch: char) -> bool {
        ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '/' | '+')
    }

    let mut cursor = Cursor { rest: source };
    while let Some(token) = cursor.next() {
        let Token::Control(control) = token else {
            continue;
        };
        match control {
            "verb" => cursor.skip_verb(),
            "begin" => cursor.skip_literal_environment(),
            "string" | "meaning" => {
                cursor.next();
            }
            "detokenize" => cursor.groups(1),
            "input" | "@input" | "InputIfFileExists" | "file_input:n" | "file_get:nnN"
            | "pgfutil@input" => {
                cursor.skip_trivia();
                let filename = if cursor.rest.starts_with('{') {
                    cursor.braced_literal(filename_char)
                } else if control == "input" {
                    let name = cursor.take_while(filename_char);
                    (!name.is_empty()).then_some(name)
                } else {
                    None
                };
                if let Some(filename) = filename {
                    emit(filename);
                }
            }
            _ => {}
        }
    }
}

/// Scan common literal file arguments without expanding TeX.
pub(super) fn asset_paths(source: &str, mut emit: impl FnMut(&str, &str, usize)) {
    let mut cursor = Cursor { rest: source };
    while !cursor.rest.is_empty() {
        cursor.skip_trivia();
        let offset = source.len() - cursor.rest.len();
        let Some(token) = cursor.next() else { break };
        let Token::Control(command) = token else {
            continue;
        };
        match command {
            "verb" => cursor.skip_verb(),
            "begin" => cursor.skip_literal_environment(),
            "string" | "meaning" => {
                cursor.next();
            }
            "detokenize" => cursor.groups(1),
            "includegraphics" | "input" | "include" | "lstinputlisting" | "verbatiminput"
            | "inputminted" | "addbibresource" | "bibliography" | "DTLloaddb"
            | "csvautotabular" | "csvreader" | "includesvg" | "includepdf" => {
                cursor.eat(Token::Char('*'));
                cursor.options(2);
                if matches!(command, "inputminted" | "DTLloaddb") {
                    cursor.groups(1);
                }
                cursor.skip_trivia();
                let filename_char = |ch: char| {
                    !ch.is_control() && !matches!(ch, '\\' | '{' | '}' | '%' | '#' | '$' | '~')
                };
                let path = if command == "input" && !cursor.rest.starts_with('{') {
                    Some(cursor.take_while(|ch| filename_char(ch) && !ch.is_whitespace()))
                } else {
                    cursor.braced_literal(filename_char)
                };
                if let Some(path) = path {
                    if command == "bibliography" {
                        for path in path
                            .split(',')
                            .map(str::trim)
                            .filter(|path| !path.is_empty())
                        {
                            emit(command, path, offset);
                        }
                    } else if !path.trim().is_empty() {
                        emit(command, path.trim(), offset);
                    }
                }
            }
            _ => {}
        }
    }
}

fn declaration<'a>(
    control: &str,
    expanded: bool,
    cursor: &mut Cursor<'a>,
) -> Option<(SymbolKind, &'a str)> {
    use SymbolKind::{Command, Environment};

    let name = match control {
        "__kernel_primitive:NN" => {
            let name = cursor.command(false)?;
            cursor.command(false)?.strip_prefix("tex_")?;
            return Some((SymbolKind::Primitive, name));
        }
        "def" | "gdef" | "edef" | "xdef" => {
            let name = cursor.primitive_target(expanded)?;
            cursor.definition_body().then_some(name)?
        }
        "@namedef" | "csdef" | "csgdef" | "csedef" | "csxdef" => {
            let name = cursor.braced_literal(control_letter)?;
            cursor.definition_body().then_some(name)?
        }
        "let" | "cslet" => {
            let name = if control == "let" {
                let name = cursor.primitive_target(expanded)?;
                cursor.eat(Token::Char('='));
                name
            } else {
                cursor.braced_literal(control_letter)?
            };
            cursor.next()?;
            name
        }
        "csletcs" => {
            let name = cursor.braced_literal(control_letter)?;
            cursor.braced_literal(control_letter)?;
            name
        }
        "newcommand"
        | "renewcommand"
        | "providecommand"
        | "DeclareRobustCommand"
        | "newrobustcmd"
        | "renewrobustcmd"
        | "providerobustcmd"
        | "DeclareTextCommandDefault"
        | "ProvideTextCommandDefault" => {
            cursor.eat(Token::Char('*'));
            cursor.command_with_groups(2, 1)?
        }
        "DeclareTextCommand" | "ProvideTextCommand" => {
            let name = cursor.command(true)?;
            cursor.groups(1); // Encoding.
            cursor.options(2);
            cursor.groups(1);
            name
        }
        "NewDocumentCommand"
        | "RenewDocumentCommand"
        | "ProvideDocumentCommand"
        | "DeclareDocumentCommand"
        | "NewExpandableDocumentCommand"
        | "RenewExpandableDocumentCommand"
        | "ProvideExpandableDocumentCommand"
        | "DeclareExpandableDocumentCommand" => cursor.command_with_groups(0, 2)?,
        "NewCommandCopy" | "RenewCommandCopy" | "DeclareCommandCopy" => {
            let name = cursor.command(true)?;
            cursor.command(true)?;
            name
        }
        "DeclareMathOperator" => {
            cursor.eat(Token::Char('*'));
            cursor.command_with_groups(0, 1)?
        }
        "DeclareMathSymbol" | "DeclareMathAccent" => cursor.command_with_groups(0, 3)?,
        "DeclareMathRadical" | "DeclareMathAlphabet" => cursor.command_with_groups(0, 4)?,
        "DeclareMathDelimiter" | "DeclareFixedFont" => cursor.command_with_groups(0, 5)?,
        "DeclareTextSymbol" | "DeclareTextAccent" | "DeclarePairedDelimiter" => {
            cursor.command_with_groups(0, 2)?
        }
        "DeclareSymbolFontAlphabet" => cursor.command_with_groups(0, 1)?,
        "DeclareSIUnit" => {
            cursor.options(1);
            cursor.command_with_groups(0, 1)?
        }
        "DeclarePairedDelimiterX" => cursor.command_with_groups(1, 3)?,
        "DeclarePairedDelimiterXPP" => cursor.command_with_groups(1, 5)?,
        "UnicodeMathSymbol" => {
            // unicode-math-table.tex: code point, command, math class, description.
            let slot = cursor.braced_literal(|ch| ch == '"' || ch.is_ascii_hexdigit());
            let name = cursor.command_with_groups(0, 2)?;
            let hex = slot?.strip_prefix('"')?;
            if hex.is_empty() || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            name
        }
        "newif" => cursor
            .command(false)
            .filter(|name| name.starts_with("if") && name.len() > 2)?,
        "newlength" | "newsavebox" => cursor.command(true)?,
        "newbox" | "newcount" | "newdimen" | "newmuskip" | "newread" | "newskip" | "newtoks"
        | "newwrite" | "chardef" | "mathchardef" | "Umathchardef" => cursor.command(false)?,
        "newenvironment" | "renewenvironment" | "NewEnviron" | "RenewEnviron" => {
            cursor.eat(Token::Char('*'));
            let name = cursor.braced_literal(environment_letter)?;
            cursor.options(2);
            if control.ends_with("Environ") {
                cursor.groups(1);
                cursor.options(1);
            } else {
                cursor.groups(2);
            }
            return Some((Environment, name));
        }
        "NewDocumentEnvironment"
        | "RenewDocumentEnvironment"
        | "ProvideDocumentEnvironment"
        | "DeclareDocumentEnvironment" => {
            let name = cursor.braced_literal(environment_letter)?;
            cursor.groups(3);
            return Some((Environment, name));
        }
        "newtheorem" | "newfloat" | "DeclareFloatingEnvironment" => {
            cursor.eat(Token::Char('*'));
            if control == "DeclareFloatingEnvironment" {
                cursor.options(1);
            }
            let name = cursor.braced_literal(environment_letter)?;
            if control == "newtheorem" {
                cursor.options(1); // Shared counter.
                cursor.groups(1);
            } else if control == "newfloat" {
                cursor.groups(2);
            }
            cursor.options(1);
            return Some((Environment, name));
        }
        _ => cursor.expl3_function(control)?,
    };
    Some((Command, name))
}

pub(super) fn control_letter(ch: char) -> bool {
    ch.is_ascii_alphabetic() || matches!(ch, '@' | '_' | ':')
}

pub(super) fn environment_letter(ch: char) -> bool {
    control_letter(ch) || ch.is_ascii_digit() || matches!(ch, '*' | '-' | '.' | '+')
}

/// Locate the closing name for the opener at `opening`, even while its name is being edited.
pub(super) fn environment_end(source: &str, opening: usize) -> Option<Range<usize>> {
    let mut cursor = Cursor { rest: source };
    let mut ancestors = Vec::new();
    while let Some(tag) = cursor.next_environment(source, Some(opening)) {
        let name = &source[tag.name.clone()];
        if tag.start >= opening {
            if tag.start != opening || !tag.opening {
                return None;
            }
            if literal_environment(name)
                && let Some(after) = cursor.after_literal_end(name)
            {
                let end = source.len() - after.len() - 1;
                return Some(end - name.len()..end);
            }
            let close = cursor.unmatched_environment_end(source)?;
            let closing_name = &source[close.clone()];
            // Don't take the enclosing block's only closer for an unpaired
            // inner begin, even when both use the same name.
            if ancestors.last() == Some(&closing_name) {
                if cursor
                    .unmatched_environment_end(source)
                    .is_none_or(|outer| &source[outer] != closing_name)
                {
                    return None;
                }
            } else if closing_name != name && ancestors.contains(&closing_name) {
                return None;
            }
            return Some(close);
        }
        if tag.opening {
            if literal_environment(name) {
                cursor.rest = cursor.after_literal_end(name).unwrap_or("");
            } else {
                ancestors.push(name);
            }
        } else if let Some(matching) = ancestors.iter().rposition(|open| *open == name) {
            ancestors.truncate(matching);
        }
    }
    None
}

fn literal_environment(name: &str) -> bool {
    matches!(
        name,
        "verbatim"
            | "verbatim*"
            | "Verbatim"
            | "BVerbatim"
            | "LVerbatim"
            | "SaveVerbatim"
            | "lstlisting"
            | "minted"
            | "comment"
            | "filecontents"
            | "filecontents*"
    )
}

struct EnvironmentTag {
    start: usize,
    opening: bool,
    name: Range<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    Control(&'a str),
    Char(char),
}

#[derive(Clone, Copy)]
struct Cursor<'a> {
    rest: &'a str,
}

impl<'a> Cursor<'a> {
    fn skip_trivia(&mut self) {
        loop {
            self.rest = self
                .rest
                .trim_start_matches(|ch: char| ch.is_ascii_whitespace());
            let Some(comment) = self.rest.strip_prefix('%') else {
                break;
            };
            self.rest = comment.find(['\r', '\n']).map_or("", |end| &comment[end..]);
        }
    }

    fn take_while(&mut self, predicate: impl FnMut(char) -> bool) -> &'a str {
        let remaining = self.rest.trim_start_matches(predicate);
        let taken = &self.rest[..self.rest.len() - remaining.len()];
        self.rest = remaining;
        taken
    }

    fn next(&mut self) -> Option<Token<'a>> {
        self.skip_trivia();
        let ch = self.rest.chars().next()?;
        self.rest = &self.rest[ch.len_utf8()..];
        if ch != '\\' {
            return Some(Token::Char(ch));
        }
        let first = self.rest.chars().next()?;
        let name = if control_letter(first) {
            self.take_while(control_letter)
        } else {
            // Control symbols such as \\ and \% consume the escaped character.
            let (name, rest) = self.rest.split_at(first.len_utf8());
            self.rest = rest;
            name
        };
        Some(Token::Control(name))
    }

    fn eat(&mut self, token: Token<'_>) -> bool {
        let mut after = *self;
        if after.next() != Some(token) {
            return false;
        }
        *self = after;
        true
    }

    fn command(&mut self, grouped: bool) -> Option<&'a str> {
        if grouped && self.eat(Token::Char('{')) {
            let mut inside = *self;
            let target = inside
                .command(false)
                .filter(|_| inside.eat(Token::Char('}')));
            if target.is_some() {
                *self = inside;
            } else {
                self.through('}');
            }
            return target;
        }
        let mut after = *self;
        let Token::Control(name) = after.next()? else {
            return None;
        };
        *self = after;
        Some(name)
    }

    fn braced_literal(&mut self, is_letter: impl FnMut(char) -> bool) -> Option<&'a str> {
        if !self.eat(Token::Char('{')) {
            return None;
        }
        self.skip_trivia();
        let name = self.take_while(is_letter);
        if self.eat(Token::Char('}')) {
            return (!name.is_empty()).then_some(name);
        }
        self.through('}');
        None
    }

    fn primitive_target(&mut self, expanded: bool) -> Option<&'a str> {
        if expanded && self.eat(Token::Control("csname")) {
            self.skip_trivia();
            let name = self.take_while(control_letter);
            return (self.eat(Token::Control("endcsname")) && !name.is_empty()).then_some(name);
        }
        self.command(false)
    }

    fn command_with_groups(&mut self, options: usize, groups: usize) -> Option<&'a str> {
        let name = self.command(true)?;
        self.options(options);
        self.groups(groups);
        Some(name)
    }

    fn expl3_function(&mut self, control: &str) -> Option<&'a str> {
        let (stem, sig) = control.strip_prefix("cs_")?.split_once(':')?;
        let (operation, modifier) = stem.split_once('_').unwrap_or((stem, ""));
        if !matches!(operation, "new" | "set" | "gset") {
            return None;
        }
        let (target, args) = sig.split_at_checked(1)?;
        match (modifier, args) {
            ("eq", "N" | "c")
            | (
                "" | "protected" | "nopar" | "protected_nopar",
                "n" | "x" | "e" | "pn" | "px" | "pe",
            ) => {}
            _ => return None,
        }
        let name = match target {
            "N" => self.command(false)?,
            "c" => self.braced_literal(control_letter)?,
            _ => return None,
        };
        match (modifier, args) {
            ("eq", "N") => {
                self.command(false)?;
            }
            ("eq", "c") => {
                self.braced_literal(control_letter)?;
            }
            (_, "pn" | "px" | "pe") => {
                self.definition_body().then_some(())?;
            }
            _ => self.groups(1),
        }
        Some(name)
    }

    fn definition_body(&mut self) -> bool {
        let mut after = *self;
        while let Some(token) = after.next() {
            match token {
                Token::Char('{') => {
                    *self = after;
                    self.through('}');
                    return true;
                }
                Token::Char('}') => break,
                _ => *self = after,
            }
        }
        false
    }

    fn groups(&mut self, count: usize) {
        for _ in 0..count {
            if !self.eat(Token::Char('{')) || !self.through('}') {
                break;
            }
        }
    }

    fn options(&mut self, count: usize) {
        for _ in 0..count {
            if !self.eat(Token::Char('[')) || !self.through(']') {
                break;
            }
        }
    }

    // Skip a body iteratively, so nesting depth in source cannot grow the call stack.
    fn through(&mut self, close: char) -> bool {
        let mut depth = 0usize;
        while let Some(token) = self.next() {
            match token {
                Token::Char(ch) if ch == close && depth == 0 => return true,
                Token::Char('{') => depth += 1,
                Token::Char('}') if depth > 0 => depth -= 1,
                Token::Char('}') => return false,
                _ => {}
            }
        }
        false
    }

    fn skip_verb(&mut self) {
        let inline = self.rest.strip_prefix('*').unwrap_or(self.rest);
        let end = inline.find(['\r', '\n']).unwrap_or(inline.len());
        let line = &inline[..end];
        self.rest = if let Some(delimiter) = line.chars().next()
            && let Some(close) = line[delimiter.len_utf8()..].find(delimiter)
        {
            &inline[2 * delimiter.len_utf8() + close..]
        } else {
            &inline[end..]
        };
    }

    fn skip_literal_environment(&mut self) {
        if let Some(name) = self.braced_literal(environment_letter)
            && literal_environment(name)
        {
            self.rest = self.after_literal_end(name).unwrap_or("");
        }
    }

    fn after_literal_end(&self, name: &str) -> Option<&'a str> {
        self.rest
            .match_indices(r"\end{")
            .find_map(|(start, prefix)| {
                self.rest[start + prefix.len()..]
                    .strip_prefix(name)?
                    .strip_prefix('}')
            })
    }

    fn next_environment(
        &mut self,
        source: &'a str,
        edited_opening: Option<usize>,
    ) -> Option<EnvironmentTag> {
        while let Some(index) = self.rest.find(['\\', '%']) {
            self.rest = &self.rest[index..];
            if self.rest.starts_with('%') {
                self.skip_trivia();
                continue;
            }
            let start = source.len() - self.rest.len();
            match self.next()? {
                Token::Control(control @ ("begin" | "end")) => {
                    let mut argument = *self;
                    if !argument.eat(Token::Char('{')) {
                        continue;
                    }
                    argument.skip_trivia();
                    let name_start = source.len() - argument.rest.len();
                    let name = argument.take_while(environment_letter);
                    let editing = Some(start) == edited_opening && control == "begin";
                    if (!argument.eat(Token::Char('}')) || name.is_empty()) && !editing {
                        continue;
                    }
                    *self = argument;
                    return Some(EnvironmentTag {
                        start,
                        opening: control == "begin",
                        name: name_start..name_start + name.len(),
                    });
                }
                Token::Control("verb") => self.skip_verb(),
                Token::Control("string" | "meaning") => {
                    self.next();
                }
                Token::Control("detokenize") => self.groups(1),
                _ => {}
            }
        }
        None
    }

    fn unmatched_environment_end(&mut self, source: &'a str) -> Option<Range<usize>> {
        let mut nested = Vec::new();
        while let Some(tag) = self.next_environment(source, None) {
            let name = &source[tag.name.clone()];
            if tag.opening {
                if literal_environment(name) {
                    self.rest = self.after_literal_end(name).unwrap_or("");
                } else {
                    nested.push(name);
                }
            } else if let Some(open) = nested.pop() {
                if open != name {
                    return None;
                }
            } else {
                return Some(tag.name);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{SymbolKind::*, declarations};

    fn names(source: &str, include_internal: bool) -> Vec<(super::SymbolKind, String)> {
        let mut found = Vec::new();
        declarations(source, include_internal, |kind, name| {
            found.push((kind, name.into()))
        });
        found
    }

    fn check(source: &str, include_internal: bool, expected: &[(super::SymbolKind, &str)]) {
        let found = names(source, include_internal);
        assert_eq!(
            found
                .iter()
                .map(|(kind, name)| (*kind, name.as_str()))
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn primitives_with_prefixes_and_literal_constructed_names() {
        check(
            r"
            \global\long\protected\def\myMacro#1\stop{{#1}\} \def\nested{}}
            \gdef\globalMacro{} \edef\expanded{} \xdef\globalExpanded{}
            \global\let\alias = \def
            \def\!{\def\notADeclaration{}}
            \expandafter\def\csname byName\endcsname#1{#1}
            \expandafter\let\csname byAlias\endcsname\byName
            \@namedef{kernelStyle}#1{#1} \csdef{toolboxStyle}{value}
            \cslet{toolboxAlias}\byName \csletcs{secondAlias}{byName}
            \newif\ifReady \newdimen\customWidth
        ",
            false,
            &[
                (Command, "myMacro"),
                (Command, "globalMacro"),
                (Command, "expanded"),
                (Command, "globalExpanded"),
                (Command, "alias"),
                (Command, "byName"),
                (Command, "byAlias"),
                (Command, "kernelStyle"),
                (Command, "toolboxStyle"),
                (Command, "toolboxAlias"),
                (Command, "secondAlias"),
                (Command, "ifReady"),
                (Command, "customWidth"),
            ],
        );
    }

    #[test]
    fn latex_xparse_and_package_forms() {
        check(
            r##"
            \newcommand* % across a comment
                {\MyCmd}[2][{a]b}]{#1#2 \def\bodyOnly{}}
            \renewcommand\MyCmd[1]{#1} \providecommand{\fallback}{}
            \DeclareRobustCommand{\reliable}{} \newrobustcmd{\robust}{}
            \NewDocumentCommand{\document}{O{a}m}{#2}
            \RenewDocumentCommand\updated{m}{#1}
            \ProvideDocumentCommand{\elseif}{m}{#1}
            \DeclareDocumentCommand{\declared}{m}{#1}
            \NewExpandableDocumentCommand{\expandable}{m}{#1}
            \NewCommandCopy{\copied}{\document}
            \newenvironment{box-2*}[1][default]{\def\startOnly{}}{\def\endOnly{}}
            \renewenvironment{box-2*}{}{} \NewEnviron{capture}{\BODY}
            \NewDocumentEnvironment{frame}{m}{#1}{}
            \RenewDocumentEnvironment{frame}{}{}{}
            \ProvideDocumentEnvironment{spare}{}{}{}
            \DeclareDocumentEnvironment{declared}{}{}{}
            \newtheorem*{lemma*}{Lemma} \newtheorem{corollary}[theorem]{Corollary}
            \newfloat{algorithm}{tbp}{loa}[section]
            \DeclareFloatingEnvironment[fileext=loc]{chart}
            \DeclareMathOperator*{\argmax}{arg\,max}
            \DeclareMathSymbol{\diamondop}{\mathbin}{symbols}{"0A}
            \DeclarePairedDelimiter{\norm}{\lVert}{\rVert}
            \DeclareTextSymbol{\textny}{T1}{9}
            \DeclareSIUnit[quantity-product={}]{\mille}{\textperthousand}
            \newlength{\columnGap}
            \UnicodeMathSymbol{"1D6FC}{\mitalpha   }{\mathalpha}{mathematical italic small alpha}%
        "##,
            false,
            &[
                (Command, "MyCmd"),
                (Command, "MyCmd"),
                (Command, "fallback"),
                (Command, "reliable"),
                (Command, "robust"),
                (Command, "document"),
                (Command, "updated"),
                (Command, "elseif"),
                (Command, "declared"),
                (Command, "expandable"),
                (Command, "copied"),
                (Environment, "box-2*"),
                (Environment, "box-2*"),
                (Environment, "capture"),
                (Environment, "frame"),
                (Environment, "frame"),
                (Environment, "spare"),
                (Environment, "declared"),
                (Environment, "lemma*"),
                (Environment, "corollary"),
                (Environment, "algorithm"),
                (Environment, "chart"),
                (Command, "argmax"),
                (Command, "diamondop"),
                (Command, "norm"),
                (Command, "textny"),
                (Command, "mille"),
                (Command, "columnGap"),
                (Command, "mitalpha"),
            ],
        );
    }

    #[test]
    fn filters_internal_targets_without_filtering_introducers() {
        let source = r"
            \makeatletter
            \def\foo@helper{} \newenvironment{box@impl}{}{}
            \makeatother
            \ExplSyntaxOn
            \cs_new_protected:Npn \__pkg_helper:n #1 {#1}
            \cs_gset:cpn { pkg_setup: } {}
            \cs_set_eq:cN {pkg_alias:n} \__pkg_helper:n
            \cs_new:Nn \Public {visible}
            \cs_new_eq:cc {PublicAlias} {Public}
            \NewDocumentCommand\PublicTwo{}{}
            \cs_generate_variant:Nn \__pkg_helper:n { V }
            \ExplSyntaxOff
        ";
        let public = [
            (Command, "Public"),
            (Command, "PublicAlias"),
            (Command, "PublicTwo"),
        ];
        check(source, false, &public);
        check(
            source,
            true,
            &[
                (Command, "foo@helper"),
                (Environment, "box@impl"),
                (Command, "__pkg_helper:n"),
                (Command, "pkg_setup:"),
                (Command, "pkg_alias:n"),
                public[0],
                public[1],
                public[2],
            ],
        );
    }

    #[test]
    fn skips_comments_escapes_literals_and_references() {
        check(
            r"
            % \def\commented{}
            \\def\escaped{} \\% \newcommand{\commentAfterEscape}{}
            \% \def\afterEscapedPercent{\{\} % } \def\alsoCommented{}
            }
            \string\newcommand{\stringified}{} \meaning\def\inspected{}
            \detokenize{\def\textual{}}
            \verb|\def\inlineLiteral{}| \verb*🦀\def\starredLiteral{}🦀
            \verb|\def\unfinishedLiteral{}
            \begin{verbatim*}
              \def\verbatimLiteral{}
            \end{verbatim*}
            \begin{filecontents}{not-read.tex}
              \def\inAnotherFile{}
            \end{filecontents}
            \begin{document}\input{not-read.tex}\unknown{\onlyAReference}\end{document}
            \\\def\afterControlSymbol{}
        ",
            false,
            &[
                (Command, "afterEscapedPercent"),
                (Command, "afterControlSymbol"),
            ],
        );
    }

    #[test]
    fn malformed_targets_do_not_spill_and_truncated_utf8_boundaries_are_safe() {
        let source = r#"
            \newcommand{\one\two}{}
            \newcommand{\def\notATarget{}}
            \newenvironment{bad name}{}{}
            \NewDocumentEnvironment{prefix#1}{}{}{}
            \UnicodeMathSymbol{notHex}{\notASymbol}{\mathord}{}
            \def\onlyParameters#1}
            \newcommand invalid
            \newenvironment{works}{}{}
            \def\last{🦀
        "#;
        // A started but unfinished replacement is useful while typing.
        check(source, false, &[(Environment, "works"), (Command, "last")]);
        check(r"\newcommand", false, &[]);
        for (end, _) in source.char_indices() {
            names(&source[..end], true);
        }
        check(
            "% ignored\r\\def\\afterCr{}\r\n\\",
            false,
            &[(Command, "afterCr")],
        );
    }

    #[test]
    fn deeply_nested_bodies_are_iterative() {
        let source = format!(
            r"\def\outerMacro{{{}\def\innerMacro{{}}{}}}\def\after{{}}",
            "{".repeat(16_384),
            "}".repeat(16_384)
        );
        check(
            &source,
            false,
            &[(Command, "outerMacro"), (Command, "after")],
        );
    }
}
