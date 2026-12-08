use gpui_kit::{
    App, Hsla,
    component::{Theme, ThemeMode},
    rgb,
};

pub(crate) const BACKGROUND: u32 = 0x18191d;
pub(crate) const SURFACE: u32 = 0x22242a;
pub(crate) const ELEVATED: u32 = 0x292b35;
pub(crate) const BORDER: u32 = 0x363840;
const CONTROL_BORDER: u32 = 0x6a6d7b;
pub(crate) const ACCENT: u32 = 0xa18cd1;
pub(crate) const TEXT: u32 = 0xe8e8ec;
pub(crate) const SECONDARY_TEXT: u32 = 0xa8adb7;
pub(crate) const MUTED_TEXT: u32 = 0x9298a3;
pub(crate) const ACCENT_FOREGROUND: u32 = 0x18191d;

fn color(hex: u32) -> Hsla {
    Hsla::from(rgb(hex))
}

pub(crate) fn apply(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.background = color(BACKGROUND);
        theme.foreground = color(TEXT);
        theme.border = color(CONTROL_BORDER);
        theme.input = color(CONTROL_BORDER);
        theme.ring = color(ACCENT);
        theme.title_bar = color(BACKGROUND);
        theme.title_bar_border = color(BORDER);
        theme.sidebar = color(SURFACE);
        theme.sidebar_border = color(BORDER);
        theme.sidebar_foreground = color(TEXT);

        theme.accent = color(ACCENT);
        theme.accent_foreground = color(ACCENT_FOREGROUND);
        theme.primary = color(ACCENT);
        theme.primary_foreground = color(ACCENT_FOREGROUND);
        theme.button_primary = color(ACCENT);
        theme.button_primary_foreground = color(ACCENT_FOREGROUND);

        theme.secondary = color(SURFACE);
        theme.secondary_foreground = color(SECONDARY_TEXT);
        theme.muted = color(SURFACE);
        theme.muted_foreground = color(MUTED_TEXT);
        theme.popover = color(ELEVATED);
        theme.popover_foreground = color(TEXT);
        theme.accordion = color(ELEVATED);
    });
}
