use gpui::{Hsla, Rgba, rgb};

/// Complete design token palette matching the Shellbay Dark (`ui/01`–`ui/14`)
/// and Light (`ui/15`–`ui/17`) mockups.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub is_dark: bool,

    // Window & layout surfaces
    pub bg_window: Rgba,
    pub bg_sidebar: Rgba,
    pub bg_header: Rgba,
    pub bg_terminal: Rgba,
    pub bg_pane_header: Rgba,
    pub bg_surface: Rgba,
    pub bg_surface_hover: Rgba,
    pub bg_surface_active: Rgba,
    pub bg_input: Rgba,
    pub bg_modal: Rgba,
    pub bg_modal_backdrop: Hsla,

    // Borders
    pub border_subtle: Rgba,
    pub border_strong: Rgba,
    pub border_focused_pane: Rgba,

    // Typography
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub text_on_accent: Rgba,

    // Semantic status & accents
    pub accent_green: Rgba,
    pub accent_green_bg: Rgba,
    pub accent_green_border: Rgba,
    pub status_amber: Rgba,
    pub status_amber_bg: Rgba,
    pub status_stopped: Rgba,
    pub danger_red: Rgba,
    pub danger_red_bg: Rgba,

    // Broadcast banner
    pub broadcast_banner_bg: Rgba,
    pub broadcast_banner_text: Rgba,

    // Terminal 16-color ANSI palette
    pub ansi_palette: [Rgba; 16],
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            is_dark: true,

            bg_window: rgb(0x0D1117),
            bg_sidebar: rgb(0x11161D),
            bg_header: rgb(0x131922),
            bg_terminal: rgb(0x0B0F14),
            bg_pane_header: rgb(0x111720),
            bg_surface: rgb(0x18202B),
            bg_surface_hover: rgb(0x1E2836),
            bg_surface_active: rgb(0x212D3C),
            bg_input: rgb(0x151B24),
            bg_modal: rgb(0x141A22),
            bg_modal_backdrop: Hsla {
                h: 0.0,
                s: 0.0,
                l: 0.0,
                a: 0.62,
            },

            border_subtle: rgb(0x212A36),
            border_strong: rgb(0x2D3949),
            border_focused_pane: rgb(0x2EA67D),

            text_primary: rgb(0xE6EDF3),
            text_secondary: rgb(0x9BA7B4),
            text_muted: rgb(0x6E7B8B),
            text_on_accent: rgb(0x081712),

            accent_green: rgb(0x34D399),
            accent_green_bg: rgb(0x12332A),
            accent_green_border: rgb(0x267A5E),
            status_amber: rgb(0xEAB308),
            status_amber_bg: rgb(0x2B2412),
            status_stopped: rgb(0x6B7280),
            danger_red: rgb(0xF87171),
            danger_red_bg: rgb(0x2E191C),

            broadcast_banner_bg: rgb(0x102A22),
            broadcast_banner_text: rgb(0x5EEAD4),

            ansi_palette: [
                rgb(0x161B22), // 0 black
                rgb(0xF87171), // 1 red
                rgb(0x34D399), // 2 green
                rgb(0xFBBF24), // 3 yellow
                rgb(0x60A5FA), // 4 blue
                rgb(0xC084FC), // 5 magenta
                rgb(0x2DD4BF), // 6 cyan
                rgb(0xD1D5DB), // 7 white
                rgb(0x4B5563), // 8 bright black
                rgb(0xFCA5A5), // 9 bright red
                rgb(0x6EE7B7), // 10 bright green
                rgb(0xFDE68A), // 11 bright yellow
                rgb(0x93C5FD), // 12 bright blue
                rgb(0xD8B4FE), // 13 bright magenta
                rgb(0x5EEAD4), // 14 bright cyan
                rgb(0xF9FAFB), // 15 bright white
            ],
        }
    }

    pub fn light() -> Self {
        Self {
            is_dark: false,

            bg_window: rgb(0xF7F9FB),
            bg_sidebar: rgb(0xEEF2F6),
            bg_header: rgb(0xF4F7FA),
            bg_terminal: rgb(0xFFFFFF),
            bg_pane_header: rgb(0xF3F6F9),
            bg_surface: rgb(0xFFFFFF),
            bg_surface_hover: rgb(0xE6ECF2),
            bg_surface_active: rgb(0xDCE4EC),
            bg_input: rgb(0xFFFFFF),
            bg_modal: rgb(0xFFFFFF),
            bg_modal_backdrop: Hsla {
                h: 0.0,
                s: 0.0,
                l: 0.0,
                a: 0.32,
            },

            border_subtle: rgb(0xDCE3EC),
            border_strong: rgb(0xC5D0DC),
            border_focused_pane: rgb(0x1D9A6C),

            text_primary: rgb(0x111827),
            text_secondary: rgb(0x4B5563),
            text_muted: rgb(0x6B7280),
            text_on_accent: rgb(0xFFFFFF),

            accent_green: rgb(0x108A61),
            accent_green_bg: rgb(0xDFF4EC),
            accent_green_border: rgb(0x6DC5A4),
            status_amber: rgb(0xB45309),
            status_amber_bg: rgb(0xFEF3C7),
            status_stopped: rgb(0x9CA3AF),
            danger_red: rgb(0xDC2626),
            danger_red_bg: rgb(0xFEE2E2),

            broadcast_banner_bg: rgb(0xDFF4EC),
            broadcast_banner_text: rgb(0x0F6E4E),

            ansi_palette: [
                rgb(0x1F2937), // 0 black
                rgb(0xDC2626), // 1 red
                rgb(0x059669), // 2 green
                rgb(0xD97706), // 3 yellow
                rgb(0x2563EB), // 4 blue
                rgb(0x9333EA), // 5 magenta
                rgb(0x0D9488), // 6 cyan
                rgb(0x6B7280), // 7 white
                rgb(0x4B5563), // 8 bright black
                rgb(0xEF4444), // 9 bright red
                rgb(0x10B981), // 10 bright green
                rgb(0xF59E0B), // 11 bright yellow
                rgb(0x3B82F6), // 12 bright blue
                rgb(0xA855F7), // 13 bright magenta
                rgb(0x14B8A6), // 14 bright cyan
                rgb(0x111827), // 15 bright white
            ],
        }
    }
}
