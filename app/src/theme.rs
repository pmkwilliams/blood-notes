//! Geist-Blood design system tokens (Light & Dark), typography scale, and bundled Geist fonts.

use rune::{Color, Family, Shadow, TextStyle};

/// Bundled Geist Sans & Geist Mono TTF font files for `AppSpec::fonts`.
pub const BUNDLED_FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Geist-Bold.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Regular.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Medium.ttf"),
];

/// Primary sans and monospace family names registered by `BUNDLED_FONTS`.
pub const FONT_FAMILIES: (&str, &str) = ("Geist", "Geist Mono");

/// Geometry radii matching DESIGN.md Section 6:
/// base 6pt controls, and an 18pt inset desktop body card concentric with Apple Notes'
/// 26pt macOS Tahoe outer window corner across the 8pt `FRAME_INSET` gutter (`26 - 8 = 18`).
pub mod radius {
    pub const SM: f32 = 4.0;
    pub const MD: f32 = 6.0;
    pub const LG: f32 = 8.0;
    pub const XL: f32 = 12.0;
    pub const BODY: f32 = super::WINDOW_CORNER_RADIUS - super::FRAME_INSET;
    pub const PILL: f32 = 999.0;
}

/// 4px base grid spacing scale.
pub mod space {
    pub const S1: f32 = 4.0;
    pub const S2: f32 = 8.0;
    pub const S3: f32 = 12.0;
    pub const S4: f32 = 16.0;
    pub const S6: f32 = 24.0;
    pub const S8: f32 = 32.0;
}

/// Breakpoint below which Blood Notes switches to Android/mobile single-pane layout.
pub const MOBILE_BREAKPOINT: f32 = 720.0;

/// Desktop sidebar rail default width and resize bounds.
pub const SIDEBAR_WIDTH: f32 = 276.0;
pub const SIDEBAR_MIN_WIDTH: f32 = 224.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 380.0;

/// Outer macOS Tahoe unified-toolbar window corner radius (matching Apple Notes).
pub const WINDOW_CORNER_RADIUS: f32 = 26.0;

/// Outer window padding around the framed inset body surface on desktop (`py-2 pe-2`, `ps-2`/`ps-px`).
pub const FRAME_INSET: f32 = 8.0;

/// Desktop sidebar header and main card header height (32pt inside the 9pt top inset -> center y = 25pt,
/// dead-center with macOS traffic lights at `(19, 18)`).
pub const HEADER_HEIGHT: f32 = 32.0;

/// Mobile header height for both panes.
pub const HEADER_HEIGHT_MOBILE: f32 = 54.0;

/// Smallest touch target on mobile.
pub const TOUCH_TARGET: f32 = 44.0;

/// Horizontal gutter shared by everything in the mobile layout.
pub const MOBILE_GUTTER: f32 = 20.0;

/// Distraction-free centered editor canvas maximum width (~75–78 chars/line).
pub const EDITOR_MAX_WIDTH: f32 = 680.0;

/// Blood Language + Geist warm editorial palette (Light & Dark).
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    pub canvas: Color,
    pub sidebar: Color,
    pub surface: Color,
    pub surface_hover: Color,
    pub ink: Color,
    pub ink_muted: Color,
    pub ink_subtle: Color,
    pub border: Color,
    pub border_strong: Color,
    /// Unchecked checkbox outline: at least 3:1 against `canvas`, unlike the hairlines.
    pub checkbox_border: Color,
    pub primary_bg: Color,
    pub primary_fg: Color,
    pub accent_red: Color,
    pub accent_red_soft: Color,
    /// Warm parchment gold (`#d1bc8c`) for editorial quote bars, selection ticks, and brass cues.
    pub accent_warm: Color,
    /// Readable warm gold/antique-brass foreground (`#d1bc8c` dark / `#695328` light, >= 4.5:1 AA)
    /// for inline code, links, `#tags`, and list progress indicators.
    pub accent_warm_ink: Color,
    /// Soft translucent parchment-gold tint.
    pub accent_warm_soft: Color,
    /// Warm weathered stone (`#a8a195`) for list markers, subtle dividers, and secondary metadata.
    pub stone: Color,
    /// Crimson for small error text: at least 4.5:1 on `modal_bg`, which `accent_red` misses in dark.
    pub error_text: Color,
    /// Destructive hover foreground: at least 4.5:1 over `accent_red_soft` on every surface.
    pub destructive_hover_text: Color,
    pub scrim: Color,
    pub modal_bg: Color,
    pub selection_bg: Color,
}

impl Palette {
    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self::dark()
        } else {
            Self::light()
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            canvas: Color::srgb(0xfaf8f3),
            sidebar: Color::srgb(0xf3efe6),
            surface: Color::srgb(0xeee9de),
            surface_hover: Color::srgb(0xe5dfd2),
            ink: Color::srgb(0x171614),
            ink_muted: Color::srgb(0x4a463f),
            ink_subtle: Color::srgb(0x524d45),
            border: Color::srgb(0xe2dcd0),
            border_strong: Color::srgba(0x4a463f38),
            checkbox_border: Color::srgba(0x4a463fa8),
            primary_bg: Color::srgb(0x171614),
            primary_fg: Color::srgb(0xfaf8f3),
            accent_red: Color::srgb(0xdc1f3a),
            accent_red_soft: Color::srgba(0xdc1f3a18),
            accent_warm: Color::srgb(0xd1bc8c),
            accent_warm_ink: Color::srgb(0x695328),
            accent_warm_soft: Color::srgba(0xd1bc8c30),
            stone: Color::srgb(0xa8a195),
            error_text: Color::srgb(0xc41832),
            destructive_hover_text: Color::srgb(0xa61128),
            scrim: Color::srgba(0x17161440),
            modal_bg: Color::srgb(0xfaf8f3),
            selection_bg: Color::srgba(0xdc1f3a24),
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            canvas: Color::srgb(0x11100e),
            sidebar: Color::srgb(0x090909),
            surface: Color::srgb(0x191816),
            surface_hover: Color::srgb(0x24221f),
            ink: Color::srgb(0xefede7),
            ink_muted: Color::srgb(0xa8a195),
            ink_subtle: Color::srgb(0x968f83),
            border: Color::srgb(0x23211e),
            border_strong: Color::srgba(0xa8a19540),
            checkbox_border: Color::srgba(0xa8a19599),
            primary_bg: Color::srgb(0xefede7),
            primary_fg: Color::srgb(0x090909),
            accent_red: Color::srgb(0xdc1f3a),
            accent_red_soft: Color::srgba(0xdc1f3a26),
            accent_warm: Color::srgb(0xd1bc8c),
            accent_warm_ink: Color::srgb(0xd1bc8c),
            accent_warm_soft: Color::srgba(0xd1bc8c26),
            stone: Color::srgb(0xa8a195),
            error_text: Color::srgb(0xff4258),
            destructive_hover_text: Color::srgb(0xff6b80),
            scrim: Color::srgba(0x09090994),
            modal_bg: Color::srgb(0x151412),
            selection_bg: Color::srgba(0xdc1f3a36),
        }
    }

    /// Crisp 1px warm stone outline around the inset Geist body surface (`blood-lang.org` `#23211e`/`#383531`).
    pub fn inset_card_outline(&self) -> Color {
        if self.dark {
            Color::srgba(0xa8a19530)
        } else {
            Color::srgba(0x4a463f22)
        }
    }

    /// Subtle `shadcn-geist` `--ds-shadow-small` drop shadow under the inset body surface.
    pub fn inset_card_shadow(&self) -> Shadow {
        if self.dark {
            Shadow {
                x: 0.0,
                y: 1.0,
                blur: 2.0,
                spread: 0.0,
                color: Color::srgba(0x00000029),
                inset: false,
            }
        } else {
            Shadow {
                x: 0.0,
                y: 2.0,
                blur: 2.0,
                spread: 0.0,
                color: Color::srgba(0x0000000a),
                inset: false,
            }
        }
    }

    /// Resize handle hover peak color: warm parchment brass sheen in dark, warm stone in light.
    pub fn resize_hover_color(&self) -> Color {
        if self.dark {
            Color::srgba(0xd1bc8c66)
        } else {
            Color::srgba(0xa8a19599)
        }
    }

    /// Resize handle active drag peak color (`var(--ring)` in Geist, using Blood's crimson ring).
    pub fn resize_drag_color(&self) -> Color {
        if self.dark {
            self.error_text
        } else {
            self.accent_red
        }
    }

    /// Ghost toggle hover fill matching warm stone/bone surfaces.
    pub fn ghost_hover_bg(&self) -> Color {
        if self.dark {
            Color::srgba(0xefede717)
        } else {
            Color::srgba(0x4a463f14)
        }
    }

    /// Ghost toggle press fill matching warm stone/bone surfaces.
    pub fn ghost_press_bg(&self) -> Color {
        if self.dark {
            Color::srgba(0xefede721)
        } else {
            Color::srgba(0x4a463f1f)
        }
    }

    /// Translucent document-colored fill paired with a small backdrop blur for floating top
    /// controls (`sidebar-toggle` in Focus Mode, `btn-toggle-pin`, `btn-overflow-menu`, mobile Back).
    /// Low opacity (~48–52%) lets blurred document prose visibly bleed through the frosted glass.
    pub fn floating_control_bg(&self) -> Color {
        if self.dark {
            Color::srgba(0x11100e7a)
        } else {
            Color::srgba(0xfaf8f385)
        }
    }

    pub fn modal_contact_shadow(&self) -> Shadow {
        Shadow {
            x: 0.0,
            y: 2.0,
            blur: 6.0,
            spread: 0.0,
            color: if self.dark {
                Color::srgba(0x00000080)
            } else {
                Color::srgba(0x00000014)
            },
            inset: false,
        }
    }

    pub fn modal_shadow(&self) -> Shadow {
        if self.dark {
            Shadow {
                x: 0.0,
                y: 20.0,
                blur: 48.0,
                spread: 0.0,
                color: Color::srgba(0x000000aa),
                inset: false,
            }
        } else {
            Shadow {
                x: 0.0,
                y: 16.0,
                blur: 40.0,
                spread: 0.0,
                color: Color::srgba(0x00000024),
                inset: false,
            }
        }
    }

    pub fn popover_contact_shadow(&self) -> Shadow {
        Shadow {
            x: 0.0,
            y: 1.5,
            blur: 4.0,
            spread: 0.0,
            color: if self.dark {
                Color::srgba(0x00000070)
            } else {
                Color::srgba(0x00000012)
            },
            inset: false,
        }
    }

    pub fn popover_shadow(&self) -> Shadow {
        if self.dark {
            Shadow {
                x: 0.0,
                y: 8.0,
                blur: 24.0,
                spread: 0.0,
                color: Color::srgba(0x00000088),
                inset: false,
            }
        } else {
            Shadow {
                x: 0.0,
                y: 8.0,
                blur: 20.0,
                spread: 0.0,
                color: Color::srgba(0x00000018),
                inset: false,
            }
        }
    }

    pub fn fab_contact_shadow(&self) -> Shadow {
        Shadow {
            x: 0.0,
            y: 1.0,
            blur: 3.0,
            spread: 0.0,
            color: if self.dark {
                Color::srgba(0x00000090)
            } else {
                Color::srgba(0x0000001c)
            },
            inset: false,
        }
    }

    pub fn fab_shadow(&self) -> Shadow {
        Shadow {
            x: 0.0,
            y: 6.0,
            blur: 16.0,
            spread: 0.0,
            color: if self.dark {
                Color::srgba(0x00000070)
            } else {
                Color::srgba(0x00000022)
            },
            inset: false,
        }
    }

    /// Crisp 1px top inner specular highlight for floating dark surfaces on warm obsidian.
    pub fn top_specular(&self) -> Option<Shadow> {
        self.dark.then_some(Shadow {
            x: 0.0,
            y: 1.0,
            blur: 0.0,
            spread: 0.0,
            color: Color::srgba(0xd1bc8c18),
            inset: true,
        })
    }

    /// Subtle 1px top inner specular hairline for recessed dark cards (code blocks, keycaps).
    pub fn card_specular(&self) -> Option<Shadow> {
        self.dark.then_some(Shadow {
            x: 0.0,
            y: 1.0,
            blur: 0.0,
            spread: 0.0,
            color: Color::srgba(0xd1bc8c10),
            inset: true,
        })
    }

    /// Crisp 1px mechanical bottom bevel for keyboard keycaps.
    pub fn keycap_bevel(&self) -> Shadow {
        Shadow {
            x: 0.0,
            y: 1.0,
            blur: 0.0,
            spread: 0.0,
            color: self.border_strong,
            inset: false,
        }
    }

    /// Softer completed strikethrough (~72% alpha of `ink_subtle`) so completed items stay legible.
    pub fn strike_color(&self) -> Color {
        if self.dark {
            Color::srgba(0x8a8a8ab8)
        } else {
            Color::srgba(0x616161b8)
        }
    }
}

/// Geist typography tokens.
pub mod ty {
    use super::*;

    pub const TITLE: TextStyle = TextStyle::new(30.0, 600.0)
        .family(Family::Sans)
        .lh(38.0)
        .tracking(-0.55);

    pub const TITLE_MOBILE: TextStyle = TextStyle::new(28.0, 600.0)
        .family(Family::Sans)
        .lh(36.0)
        .tracking(-0.5);

    pub const H1: TextStyle = TextStyle::new(24.0, 600.0)
        .family(Family::Sans)
        .lh(30.0)
        .tracking(-0.35);

    pub const H2: TextStyle = TextStyle::new(20.0, 600.0)
        .family(Family::Sans)
        .lh(28.0)
        .tracking(-0.25);

    pub const H3: TextStyle = TextStyle::new(17.5, 600.0)
        .family(Family::Sans)
        .lh(24.0)
        .tracking(-0.1);

    pub const BODY: TextStyle = TextStyle::new(16.0, 400.0)
        .family(Family::Sans)
        .lh(26.0);

    pub const BODY_MEDIUM: TextStyle = TextStyle::new(16.0, 500.0)
        .family(Family::Sans)
        .lh(26.0);

    pub const QUOTE: TextStyle = TextStyle::new(16.0, 400.0)
        .family(Family::Sans)
        .italic()
        .lh(26.0);

    pub const UI: TextStyle = TextStyle::new(14.0, 400.0)
        .family(Family::Sans)
        .lh(20.0);

    pub const UI_MEDIUM: TextStyle = TextStyle::new(14.0, 500.0)
        .family(Family::Sans)
        .lh(20.0);

    pub const UI_SEMIBOLD: TextStyle = TextStyle::new(14.0, 600.0)
        .family(Family::Sans)
        .lh(20.0);

    pub const SMALL: TextStyle = TextStyle::new(13.0, 400.0)
        .family(Family::Sans)
        .lh(18.0);

    pub const SMALL_MEDIUM: TextStyle = TextStyle::new(13.0, 500.0)
        .family(Family::Sans)
        .lh(18.0);

    pub const SECTION: TextStyle = TextStyle::new(11.5, 600.0)
        .family(Family::Sans)
        .lh(16.0)
        .tracking(0.6);

    pub const MONO: TextStyle = TextStyle::new(14.5, 400.0)
        .family(Family::Mono)
        .lh(22.0);

    pub const MONO_SM: TextStyle = TextStyle::new(13.0, 400.0)
        .family(Family::Mono)
        .lh(18.0);

    pub const MONO_XS: TextStyle = TextStyle::new(12.0, 500.0)
        .family(Family::Mono)
        .lh(16.0);

    // Mobile is read at arm's length: generous UpNote-grade type scale.

    const H1_MOBILE: TextStyle = TextStyle::new(28.0, 600.0)
        .family(Family::Sans)
        .lh(36.0)
        .tracking(-0.5);

    const BODY_MOBILE: TextStyle = TextStyle::new(18.0, 400.0)
        .family(Family::Sans)
        .lh(28.0);

    const BODY_MEDIUM_MOBILE: TextStyle = TextStyle::new(18.0, 500.0)
        .family(Family::Sans)
        .lh(28.0);

    const QUOTE_MOBILE: TextStyle = TextStyle::new(18.0, 400.0)
        .family(Family::Sans)
        .italic()
        .lh(28.0);

    const H2_MOBILE: TextStyle = TextStyle::new(22.0, 600.0)
        .family(Family::Sans)
        .lh(30.0)
        .tracking(-0.3);

    const H3_MOBILE: TextStyle = TextStyle::new(19.0, 600.0)
        .family(Family::Sans)
        .lh(26.0)
        .tracking(-0.15);

    const BRAND_MOBILE: TextStyle = TextStyle::new(20.0, 600.0)
        .family(Family::Sans)
        .lh(26.0)
        .tracking(-0.2);

    const FILTER_MOBILE: TextStyle = TextStyle::new(16.0, 500.0)
        .family(Family::Sans)
        .lh(22.0);

    const ROW_TITLE_MOBILE: TextStyle = TextStyle::new(17.5, 600.0)
        .family(Family::Sans)
        .lh(23.0)
        .tracking(-0.15);

    const GROUP: TextStyle = TextStyle::new(12.0, 500.0)
        .family(Family::Sans)
        .lh(16.0);

    const GROUP_MOBILE: TextStyle = TextStyle::new(13.0, 500.0)
        .family(Family::Sans)
        .lh(18.0);

    const PREVIEW_MOBILE: TextStyle = TextStyle::new(15.0, 400.0)
        .family(Family::Sans)
        .lh(21.0);

    const CODE_MOBILE: TextStyle = TextStyle::new(15.0, 400.0)
        .family(Family::Mono)
        .lh(23.0);

    const SECTION_MOBILE: TextStyle = TextStyle::new(13.0, 600.0)
        .family(Family::Sans)
        .lh(18.0)
        .tracking(0.5);

    const META_MOBILE: TextStyle = TextStyle::new(13.5, 400.0)
        .family(Family::Sans)
        .lh(18.0);

    const MONO_FIELD_MOBILE: TextStyle = TextStyle::new(15.0, 400.0)
        .family(Family::Mono)
        .lh(21.0);

    const TOOLBAR_MOBILE: TextStyle = TextStyle::new(17.0, 500.0)
        .family(Family::Sans)
        .lh(22.0);

    const fn pick(mobile: bool, on_mobile: TextStyle, on_desktop: TextStyle) -> TextStyle {
        if mobile { on_mobile } else { on_desktop }
    }

    /// Paragraphs, list items and the fields they are typed into.
    pub const fn body(mobile: bool) -> TextStyle {
        pick(mobile, BODY_MOBILE, BODY)
    }

    /// Line height of [`body`], for centering controls on a first line.
    pub const fn body_line(mobile: bool) -> f32 {
        if mobile { 28.0 } else { 26.0 }
    }

    pub const fn body_medium(mobile: bool) -> TextStyle {
        pick(mobile, BODY_MEDIUM_MOBILE, BODY_MEDIUM)
    }

    pub const fn quote(mobile: bool) -> TextStyle {
        pick(mobile, QUOTE_MOBILE, QUOTE)
    }

    /// First-line headline (or leading H1) in a note.
    pub const fn headline(mobile: bool) -> TextStyle {
        pick(mobile, H1_MOBILE, TITLE)
    }

    pub const fn h1(mobile: bool) -> TextStyle {
        pick(mobile, H1_MOBILE, H1)
    }

    pub const fn h2(mobile: bool) -> TextStyle {
        pick(mobile, H2_MOBILE, H2)
    }

    pub const fn h3(mobile: bool) -> TextStyle {
        pick(mobile, H3_MOBILE, H3)
    }

    /// Code block text.
    pub const fn code(mobile: bool) -> TextStyle {
        pick(mobile, CODE_MOBILE, MONO)
    }

    /// Note and palette row titles.
    pub const fn row_title(mobile: bool) -> TextStyle {
        pick(mobile, ROW_TITLE_MOBILE, UI_MEDIUM)
    }

    /// Toolbar navigation text (`Notes`, `Done`, `Pinned`).
    pub const fn toolbar(mobile: bool) -> TextStyle {
        pick(mobile, TOOLBAR_MOBILE, SMALL_MEDIUM)
    }

    /// The line of text under a note row's title.
    pub const fn preview(mobile: bool) -> TextStyle {
        pick(mobile, PREVIEW_MOBILE, SMALL)
    }

    /// The app's name above the note list.
    pub const fn brand(mobile: bool) -> TextStyle {
        pick(mobile, BRAND_MOBILE, UI_SEMIBOLD)
    }

    /// `All Notes`, `Lists` and `Trash` view switcher.
    pub const fn filter(mobile: bool) -> TextStyle {
        pick(mobile, FILTER_MOBILE, UI_SEMIBOLD)
    }

    /// `Pinned` and `Recent` in the note list: sentence case, so they whisper.
    pub const fn group(mobile: bool) -> TextStyle {
        pick(mobile, GROUP_MOBILE, GROUP)
    }

    /// All-caps section labels.
    pub const fn section(mobile: bool) -> TextStyle {
        pick(mobile, SECTION_MOBILE, SECTION)
    }

    /// `#tags`, timestamps, counts and shortcuts.
    pub const fn meta(mobile: bool) -> TextStyle {
        pick(mobile, META_MOBILE, MONO_XS)
    }

    /// URLs and tokens in the sync modal.
    pub const fn mono_field(mobile: bool) -> TextStyle {
        pick(mobile, MONO_FIELD_MOBILE, MONO_SM)
    }
}

#[cfg(test)]
mod tests {
    use super::{FRAME_INSET, WINDOW_CORNER_RADIUS, radius};

    #[test]
    fn inset_body_corner_radius_is_concentric_with_macos_tahoe_window() {
        assert_eq!(WINDOW_CORNER_RADIUS, 26.0);
        assert_eq!(FRAME_INSET, 8.0);
        assert_eq!(radius::BODY, 18.0);
        assert_eq!(radius::BODY + FRAME_INSET, WINDOW_CORNER_RADIUS);
    }
}
