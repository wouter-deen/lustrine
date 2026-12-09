use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub template: Template,
    pub font_size: FontSize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<PageLayout>,
}

impl Settings {
    pub(crate) fn page_layout(self) -> PageLayout {
        self.layout.unwrap_or_else(|| self.template.layout())
    }

    pub(crate) fn set_page_layout(&mut self, layout: PageLayout) {
        self.layout = (layout != self.template.layout()).then_some(layout);
    }

    pub(super) fn write_geometry(self, out: &mut impl fmt::Write) -> fmt::Result {
        out.write_str(r"\usepackage[")?;
        let layout = self.page_layout();
        match (self.template, layout == self.template.layout()) {
            (Template::Article, true) => out.write_str("letterpaper,margin=1in")?,
            (Template::Compact, true) => {
                out.write_str("paperwidth=4.5in,paperheight=5in,margin=0.48in")?;
            }
            _ => {
                out.write_str(match layout.paper {
                    PaperSize::Letter => "letterpaper",
                    PaperSize::A4 => "a4paper",
                    PaperSize::Compact => "paperwidth=4.5in,paperheight=5in",
                })?;
                if layout.orientation == Orientation::Landscape {
                    out.write_str(",landscape")?;
                }
                for (name, value) in [
                    ("top", layout.margins.top),
                    ("bottom", layout.margins.bottom),
                    ("left", layout.margins.left),
                    ("right", layout.margins.right),
                ] {
                    write!(out, ",{name}={}cm", value.in_cm())?;
                }
                if let Some(width) = layout.margin_note_width {
                    write!(out, ",marginparwidth={}cm", width.in_cm())?;
                }
            }
        }
        writeln!(out, "]{{geometry}}")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Template {
    #[default]
    A4,
    Letter,
    Article,
    Compact,
}

impl Template {
    fn layout(self) -> PageLayout {
        let (paper, margins, margin_note_width) = match self {
            Self::A4 | Self::Letter => (
                if self == Self::A4 {
                    PaperSize::A4
                } else {
                    PaperSize::Letter
                },
                PageMargins {
                    top: Length(20_000),
                    bottom: Length(20_000),
                    left: Length(30_000),
                    right: Length(30_000),
                },
                Some(Length(17_500)),
            ),
            Self::Article => (PaperSize::Letter, PageMargins::all(Length(25_400)), None),
            Self::Compact => (PaperSize::Compact, PageMargins::all(Length(12_192)), None),
        };
        PageLayout {
            paper,
            orientation: Orientation::Portrait,
            margins,
            margin_note_width,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PageLayout {
    pub paper: PaperSize,
    pub orientation: Orientation,
    pub margins: PageMargins,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_note_width: Option<Length>,
}

impl PageLayout {
    pub(crate) fn validate(self) -> Result<(), String> {
        // Leave at least 1 cm of text area on each axis.
        const MIN_TEXT: u32 = 10_000;
        let (width, height) = self.paper.dimensions();
        let (width, height) = match self.orientation {
            Orientation::Portrait => (width, height),
            Orientation::Landscape => (height, width),
        };
        if self.margins.left.0.saturating_add(self.margins.right.0) > width - MIN_TEXT {
            return Err("Left and right margins must leave at least 1 cm for text.".into());
        }
        if self.margins.top.0.saturating_add(self.margins.bottom.0) > height - MIN_TEXT {
            return Err("Top and bottom margins must leave at least 1 cm for text.".into());
        }
        if self.margin_note_width.is_some_and(|notes| notes.0 > width) {
            return Err("Margin-note width cannot exceed the page width.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PaperSize {
    Letter,
    A4,
    Compact,
}

impl PaperSize {
    fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Letter => (215_900, 279_400),
            Self::A4 => (210_000, 297_000),
            Self::Compact => (114_300, 127_000),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Orientation {
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PageMargins {
    pub top: Length,
    pub bottom: Length,
    pub left: Length,
    pub right: Length,
}

impl PageMargins {
    pub(crate) fn all(value: Length) -> Self {
        Self {
            top: value,
            bottom: value,
            left: value,
            right: value,
        }
    }
}

/// Micrometers preserve the inch-based presets exactly while editing in centimeters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Length(u32);

impl Length {
    pub(crate) fn from_cm(value: &str) -> Option<Self> {
        parse_decimal(value, 4).map(Self)
    }

    pub(crate) fn in_cm(self) -> String {
        format_decimal(self.0, 4)
    }
}

/// Hundredths of a TeX point. Retains the existing `"11pt"` wire format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct FontSize(u32);

impl Default for FontSize {
    fn default() -> Self {
        Self(1100)
    }
}

impl FontSize {
    pub(crate) const PT10: Self = Self(1000);

    pub(crate) fn from_points(value: &str) -> Option<Self> {
        let size = parse_decimal(value, 2)?;
        (600..=3600).contains(&size).then_some(Self(size))
    }

    pub(crate) fn in_points(self) -> String {
        format_decimal(self.0, 2)
    }

    pub(super) fn class_option(self) -> &'static str {
        match self.0 {
            1000 => "10pt",
            1200 => "12pt",
            _ => "11pt",
        }
    }

    pub(super) fn write_override(self, out: &mut impl fmt::Write) -> fmt::Result {
        if matches!(self.0, 1000 | 1100 | 1200) {
            return Ok(());
        }
        // Preserve the article class' normal-size setup, including display and list skips.
        // LaTeX calls \normalsize again after size-changing environments.
        writeln!(out, r"\makeatletter")?;
        writeln!(out, r"\let\lustrine@normalsize\normalsize")?;
        writeln!(
            out,
            r"\renewcommand{{\normalsize}}{{\lustrine@normalsize\@setfontsize\normalsize{{{}pt}}{{{}pt}}}}",
            self.in_points(),
            format_decimal((self.0 * 6 + 2) / 5, 2),
        )?;
        writeln!(out, "\\makeatother\n\\normalsize")
    }
}

impl TryFrom<String> for FontSize {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value
            .strip_suffix("pt")
            .and_then(Self::from_points)
            .ok_or("Body size must be 6–36 pt with at most two decimal places.")
    }
}

impl From<FontSize> for String {
    fn from(value: FontSize) -> Self {
        format!("{}pt", value.in_points())
    }
}

fn parse_decimal(value: &str, places: u32) -> Option<u32> {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if (whole.is_empty() && fraction.is_empty())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
        || fraction.len() > places as usize
    {
        return None;
    }
    let whole = if whole.is_empty() {
        0
    } else {
        whole.parse::<u32>().ok()?
    };
    let fractional = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u32>().ok()?
    };
    whole
        .checked_mul(10_u32.pow(places))?
        .checked_add(fractional * 10_u32.pow(places - fraction.len() as u32))
}

fn format_decimal(value: u32, places: usize) -> String {
    let scale = 10_u32.pow(places as u32);
    let (whole, fraction) = (value / scale, value % scale);
    if fraction == 0 {
        return whole.to_string();
    }
    let fraction = format!("{fraction:0places$}");
    format!("{whole}.{}", fraction.trim_end_matches('0'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_inputs_are_bounded_and_keep_presets_exact() {
        for (text, canonical) in [(".48", "0.48"), ("1.2192", "1.2192"), ("2.5400", "2.54")] {
            assert_eq!(Length::from_cm(text).unwrap().in_cm(), canonical);
        }
        for text in ["", ".", "-1", "+1", "1e3", "1.00001", "10000000", "1.2.3"] {
            assert!(Length::from_cm(text).is_none(), "{text}");
        }
        assert_eq!(FontSize::from_points("13.50").unwrap().in_points(), "13.5");
        assert!(FontSize::from_points("5.99").is_none());
        assert!(FontSize::from_points("36.01").is_none());
        assert!(FontSize::from_points("12.001").is_none());
    }

    #[test]
    fn layout_validates_margins_against_the_oriented_paper() {
        let mut layout = Template::Compact.layout();
        layout.margins.left = Length::from_cm("8.5").unwrap();
        layout.margins.right = Length::from_cm("2.5").unwrap();
        assert!(layout.validate().is_err());
        layout.orientation = Orientation::Landscape;
        layout.validate().unwrap();
        layout.margins.top = Length(u32::MAX);
        assert!(layout.validate().is_err());
    }
}
