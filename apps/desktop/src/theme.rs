//! Neutral macOS surfaces, restrained separators, and clear interaction states.

use gpui::{App, BoxShadow, Hsla, point, px, rgba};

/// Opaque token.
fn c(hex: u32) -> Hsla {
    gpui::rgb(hex).into()
}

/// Token with an alpha channel (RGBA u32).
fn ca(hex: u32) -> Hsla {
    rgba(hex).into()
}

/// Semantic colors from design doc §2.1 (dark / light variants).
pub struct Palette {
    pub background: Hsla,
    pub surface: Hsla,
    pub overlay: Hsla,
    pub border: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub accent: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
}

pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            background: c(0x202022),
            surface: c(0x2B2B2E),
            overlay: ca(0x2B2B2EF5),
            border: ca(0xFFFFFF17),
            text_primary: c(0xF6F6F7),
            text_secondary: c(0xB3B3BA),
            accent: c(0x82BCFF),
            success: c(0x56D5AB),
            warning: c(0xFF9F0A),
            danger: c(0xFF8079),
        }
    } else {
        Palette {
            background: c(0xF6F6F7),
            surface: c(0xF0F0F2),
            overlay: ca(0xFFFFFFF5),
            border: ca(0x17171A1C),
            text_primary: c(0x1D1D20),
            text_secondary: c(0x595961),
            accent: c(0x005DBB),
            // In light mode status colors also serve as small text (sharing indicator and tags); the stock
            // system colors lack contrast (2.2:1), so use darkened shades to reach ≥4.5:1 (WCAG AA).
            success: c(0x106B4B),
            warning: c(0x994F00),
            danger: c(0xBA2723),
        }
    }
}

/// Full-screen modal scrim: distinct from the overlay token used under floating
/// chips/popups, so light mode's 95% white does not wash out the background content.
pub fn scrim(dark: bool) -> Hsla {
    if dark { ca(0x00000099) } else { ca(0x00000040) }
}

/// Floating sheets need separation from content without a bright rim or glow.
pub fn popup_shadow(dark: bool) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: if dark { ca(0x00000052) } else { ca(0x17203326) },
        offset: point(px(0.), px(8.)),
        blur_radius: px(24.),
        spread_radius: px(-3.),
        inset: false,
    }]
}

/// Write the tokens into the gpui-component global Theme. Dark is the default (§1 principle 6).
pub fn apply(dark: bool, cx: &mut App) {
    // Switches, inputs and the title bar paint the resolved tokens, while
    // application views read colors. Reconcile both in one update.
    gpui_component::Theme::update(cx, |theme| apply_palette(dark, theme));
}

fn apply_palette(dark: bool, theme: &mut gpui_component::Theme) {
    let p = palette(dark);
    let t = &mut theme.colors;

    // Keep the window backing opaque: GPUI's blurred mode on newer macOS
    // can leave sharp background windows visible through controls.
    t.background = p.background;
    t.foreground = p.text_primary;
    t.border = p.border;
    t.muted = p.surface;
    t.muted_foreground = p.text_secondary;
    t.secondary = if dark { c(0x38383C) } else { c(0xF0F0F2) };
    t.secondary_hover = if dark { c(0x414145) } else { c(0xE5E5E8) };
    t.secondary_active = if dark { c(0x4B4B50) } else { c(0xDADADD) };
    t.secondary_foreground = p.text_primary;
    t.accent = p.accent;
    t.accent_foreground = c(0xFFFFFF);
    // Filled buttons need stronger contrast for their small white labels than
    // the accent used by focus rings and switches.
    t.primary = if dark { c(0x0768D3) } else { p.accent };
    t.primary_hover = if dark { c(0x086AD4) } else { c(0x0768D3) };
    t.primary_active = if dark { c(0x005ABC) } else { c(0x0055AC) };
    t.primary_foreground = c(0xFFFFFF);
    t.danger = p.danger;
    t.danger_hover = if dark { c(0xFF827A) } else { c(0xD92D24) };
    t.danger_active = if dark { c(0xFF433C) } else { c(0xC9372C) };
    t.danger_foreground = if dark { p.background } else { c(0xFFFFFF) };
    t.success = p.success;
    t.success_foreground = if dark { p.background } else { c(0xFFFFFF) };
    t.success_hover = if dark { c(0x69DEB8) } else { c(0x106B4B) };
    t.success_active = if dark { c(0x42C599) } else { c(0x0F6347) };
    t.warning = p.warning;
    t.warning_foreground = if dark { p.background } else { c(0xFFFFFF) };
    t.warning_hover = if dark { c(0xFFAA1C) } else { c(0x994F00) };
    t.warning_active = if dark { c(0xFF9500) } else { c(0x975200) };
    t.info = p.accent;
    t.info_foreground = if dark { p.background } else { c(0xFFFFFF) };
    t.info_hover = p.accent;
    t.info_active = p.accent;
    t.overlay = p.overlay;
    t.popover = if dark { c(0x2B2B2E) } else { c(0xFFFFFF) };
    t.popover_foreground = p.text_primary;
    t.input = p.border;
    t.caret = p.text_primary;
    t.ring = p.accent;
    t.selection = if dark { ca(0x5B7FED55) } else { ca(0x476EED44) };
    t.list = p.background;
    t.list_hover = if dark { ca(0xFFFFFF0A) } else { ca(0x0000000A) };
    t.list_active = if dark { ca(0xFFFFFF10) } else { ca(0x00000014) };
    t.list_active_border = p.border;
    t.list_even = p.background;
    t.list_head = p.surface;
    t.sidebar = if dark { c(0x29292C) } else { c(0xE9E9EC) };
    t.sidebar_foreground = p.text_primary;
    t.sidebar_border = p.border;
    t.sidebar_accent = if dark { ca(0x768DAF4D) } else { ca(0x0957AD1C) };
    t.sidebar_accent_foreground = if dark { c(0xFFFFFF) } else { c(0x14243B) };
    t.sidebar_primary = p.accent;
    t.sidebar_primary_foreground = t.info_foreground;
    t.title_bar = t.background;
    t.title_bar_border = p.border;
    t.tab = p.surface;
    t.tab_active = if dark { c(0x626266) } else { c(0xFFFFFF) };
    t.tab_active_foreground = p.text_primary;
    t.tab_foreground = p.text_secondary;
    t.tab_bar = p.surface;
    t.tab_bar_segmented = if dark { c(0x3C3C40) } else { c(0xE6E6E9) };
    t.group_box = if dark { c(0x2B2B2E) } else { c(0xFFFFFF) };
    t.group_box_foreground = p.text_primary;
    t.skeleton = if dark { c(0x38383C) } else { c(0xE5E5E8) };
    t.switch = if dark { c(0x636368) } else { c(0xB6B6BC) };
    t.switch_thumb = c(0xFFFFFF);
    t.slider_bar = if dark { c(0x48484A) } else { c(0xE5E5E7) };
    t.slider_thumb = p.accent;
    t.progress_bar = p.accent;
    t.scrollbar = p.background;
    t.scrollbar_thumb = if dark { ca(0xFFFFFF26) } else { ca(0x00000026) };
    t.scrollbar_thumb_hover = if dark { ca(0xFFFFFF33) } else { ca(0x00000033) };
    t.window_border = p.border;
    t.drag_border = p.accent;
    t.drop_target = if dark { ca(0x0A84FF22) } else { ca(0x007AFF18) };
    t.link = p.accent;
    t.link_hover = if dark { c(0x409CFF) } else { c(0x0768D3) };
    t.link_active = if dark { p.accent } else { c(0x0062D1) };
    t.description_list_label = p.surface;
    t.description_list_label_foreground = p.text_secondary;
    t.table = p.background;
    t.table_head = p.surface;
    t.table_head_foreground = p.text_secondary;
    t.table_hover = t.list_hover;
    t.table_active = t.list_active;
    t.table_active_border = p.border;
    t.table_even = p.background;
    t.table_row_border = p.border;
    t.accordion = p.surface;

    theme.shadow = true;
    theme.radius = px(8.);
    theme.radius_lg = px(12.);
    theme.font_size = px(13.);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use gpui_component::ActiveTheme;

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let luminance = |color: Hsla| {
            let rgb = color.to_rgb();
            let linear = |value: f32| {
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b)
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[gpui::test]
    fn small_status_and_button_labels_remain_readable(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        for dark in [false, true] {
            cx.update(|cx| {
                apply(dark, cx);
                let t = &cx.theme().colors;
                let tokens = &cx.theme().tokens;
                assert_eq!(tokens.primary.color, t.primary);
                assert_eq!(tokens.switch.color, t.switch);
                assert_eq!(tokens.switch_thumb.color, t.switch_thumb);
                assert_eq!(tokens.title_bar.color, t.title_bar);
                assert_ne!(t.sidebar, t.background);
                assert_ne!(t.group_box, t.background);
                assert!(
                    contrast(
                        t.sidebar_accent_foreground,
                        t.sidebar.blend(t.sidebar_accent)
                    ) >= 4.5
                );
                for foreground in [t.muted_foreground, t.success, t.warning, t.accent] {
                    let badge = t.group_box.blend(foreground.opacity(0.09));
                    assert!(
                        contrast(foreground, badge) >= 4.5,
                        "badge in dark={dark}: {foreground:?}"
                    );
                }
                for background in [t.background, t.group_box, t.secondary, t.sidebar] {
                    for foreground in [
                        t.foreground,
                        t.muted_foreground,
                        t.success,
                        t.warning,
                        t.danger,
                        t.link,
                    ] {
                        assert!(
                            contrast(foreground, background) >= 4.5,
                            "text contrast in dark={dark}: {foreground:?} on {background:?}"
                        );
                    }
                }
                for (foreground, backgrounds) in [
                    (
                        t.primary_foreground,
                        [t.primary, t.primary_hover, t.primary_active],
                    ),
                    (
                        t.success_foreground,
                        [t.success, t.success_hover, t.success_active],
                    ),
                    (
                        t.warning_foreground,
                        [t.warning, t.warning_hover, t.warning_active],
                    ),
                    (
                        t.danger_foreground,
                        [t.danger, t.danger_hover, t.danger_active],
                    ),
                    (t.info_foreground, [t.info, t.info_hover, t.info_active]),
                ] {
                    for background in backgrounds {
                        assert!(
                            contrast(foreground, background) >= 4.5,
                            "button contrast in dark={dark}: {foreground:?} on {background:?}"
                        );
                    }
                }
            });
        }
    }
}
