//! Curated, typed package options. Project text is never interpolated into option syntax.

use std::collections::BTreeMap;

pub(crate) enum OptionKind {
    Toggle,
    Choice(&'static [(&'static str, &'static str)]),
    Integer { min: u8, max: u8 },
}

pub(crate) struct PackageOption {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: OptionKind,
}

impl PackageOption {
    pub(crate) fn accepts(&self, value: &str) -> bool {
        match self.kind {
            OptionKind::Toggle => matches!(value, "true" | "false"),
            OptionKind::Choice(choices) => choices.iter().any(|(key, _)| *key == value),
            OptionKind::Integer { min, max } => {
                value.bytes().all(|byte| byte.is_ascii_digit())
                    && value
                        .parse::<u8>()
                        .is_ok_and(|value| (min..=max).contains(&value))
            }
        }
    }
}

const COLORS: &[(&str, &str)] = &[
    ("black", "Black"),
    ("blue", "Blue"),
    ("cyan", "Cyan"),
    ("green", "Green"),
    ("magenta", "Magenta"),
    ("red", "Red"),
];

pub(crate) fn options_for(name: &str) -> &'static [PackageOption] {
    match name {
        "babel" => &[PackageOption {
            key: "language",
            label: "Language",
            help: "Sets the document’s hyphenation and localized labels. New projects use English.",
            kind: OptionKind::Choice(&[
                ("english", "English"),
                ("american", "American English"),
                ("british", "British English"),
            ]),
        }],
        "biblatex" => &[PackageOption {
            key: "sorting",
            label: "Bibliography order",
            help: "New projects start in citation order. BibLaTeX’s own default is name, title, then year.",
            kind: OptionKind::Choice(&[
                ("none", "Citation order"),
                ("nty", "Name, title, year"),
                ("nyt", "Name, year, title"),
                ("ynt", "Year, name, title"),
                ("ydnt", "Newest year first, then name and title"),
            ]),
        }],
        "hyperref" => &[
            PackageOption {
                key: "colorlinks",
                label: "Colored link text",
                help: "Color the text instead of drawing a border around links. Default: off.",
                kind: OptionKind::Toggle,
            },
            PackageOption {
                key: "allcolors",
                label: "All link colors",
                help: "Sets the color for every link type. Individual colors override this choice.",
                kind: OptionKind::Choice(COLORS),
            },
            PackageOption {
                key: "linkcolor",
                label: "Internal link color",
                help: "Override the shared color for internal links when colored link text is on.",
                kind: OptionKind::Choice(COLORS),
            },
            PackageOption {
                key: "urlcolor",
                label: "Web link color",
                help: "Override the shared color for web links when colored link text is on.",
                kind: OptionKind::Choice(COLORS),
            },
            PackageOption {
                key: "bookmarksdepth",
                label: "PDF bookmark depth",
                help: "0 hides section bookmarks; 1 includes sections; 2 adds subsections. Default: table-of-contents depth.",
                kind: OptionKind::Integer { min: 0, max: 5 },
            },
        ],
        "microtype" => &[
            PackageOption {
                key: "protrusion",
                label: "Margin alignment",
                help: "Let punctuation extend slightly into the margin. Default: on with supported fonts.",
                kind: OptionKind::Toggle,
            },
            PackageOption {
                key: "expansion",
                label: "Font expansion",
                help: "Allow small glyph-width adjustments for more even line breaks. Default: on with LuaLaTeX and supported fonts.",
                kind: OptionKind::Toggle,
            },
        ],
        "xcolor" => &[
            PackageOption {
                key: "dvipsnames",
                label: "dvips color names",
                help: "Add names such as RoyalBlue and ForestGreen. Default: off.",
                kind: OptionKind::Toggle,
            },
            PackageOption {
                key: "svgnames",
                label: "SVG color names",
                help: "Add names such as SteelBlue and DarkOrange. Default: off.",
                kind: OptionKind::Toggle,
            },
        ],
        _ => &[],
    }
}

pub(crate) fn valid_package_name(name: &str) -> bool {
    name.len() <= 128
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && !name.contains("..")
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+'))
}

pub(crate) fn package_lines(name: &str, options: &BTreeMap<String, String>) -> Vec<String> {
    if !valid_package_name(name) {
        return Vec::new();
    }
    let keys: Vec<_> = options_for(name)
        .iter()
        .filter_map(|option| {
            let value = options.get(option.key)?;
            if !option.accepts(value) {
                return None;
            }
            match name {
                "xcolor" => (value == "true").then(|| option.key.to_owned()),
                "babel" => Some(value.clone()),
                _ => Some(format!("{}={value}", option.key)),
            }
        })
        .collect();
    vec![if keys.is_empty() {
        format!(r"\usepackage{{{name}}}")
    } else {
        format!(r"\usepackage[{}]{{{name}}}", keys.join(","))
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_generate_only_validated_options() {
        let options: BTreeMap<_, _> = [
            ("urlcolor", "cyan"),
            ("allcolors", "blue"),
            ("bookmarksdepth", "3"),
            ("linkcolor", "red}\\input{local"),
            ("colorlinks", "true"),
            ("unknown", "unsafe"),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .into();
        assert_eq!(
            package_lines("hyperref", &options),
            [
                r"\usepackage[colorlinks=true,allcolors=blue,urlcolor=cyan,bookmarksdepth=3]{hyperref}"
            ]
        );
        assert_eq!(
            package_lines("booktabs", &options),
            [r"\usepackage{booktabs}"]
        );
        assert!(package_lines("../hyperref", &options).is_empty());
        assert!(package_lines("xcolor,hyperref", &options).is_empty());
    }

    #[test]
    fn flags_and_defaults_match_xcolor_syntax() {
        let options = BTreeMap::from([
            ("dvipsnames".to_owned(), "false".to_owned()),
            ("svgnames".to_owned(), "true".to_owned()),
        ]);
        assert_eq!(
            package_lines("xcolor", &options),
            [r"\usepackage[svgnames]{xcolor}"]
        );
        assert_eq!(
            package_lines("xcolor", &BTreeMap::new()),
            [r"\usepackage{xcolor}"]
        );
    }
}
