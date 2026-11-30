use crate::session::PaneSession;
use crate::terminal::{CellStyle, encode_paste};
use crate::theme::Theme;
use crate::ui::header::EntryRuntimeStatus;
use gpui::{
    Animation, AnimationExt, AnyElement, ClipboardItem, FontStyle, FontWeight, KeyDownEvent,
    MouseButton, MouseDownEvent, ScrollDelta, ScrollWheelEvent, SharedString, Window, canvas, div,
    prelude::*, pulsating_between, px, rgb,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

pub type TerminalInputCallback = Rc<dyn Fn(Vec<u8>, &mut Window, &mut gpui::App)>;
pub type TerminalScrollCallback = Rc<dyn Fn(isize, &mut Window, &mut gpui::App)>;
pub type TerminalActionCallback = Rc<dyn Fn(&mut Window, &mut gpui::App)>;
pub type TerminalThumbDragStart = Rc<dyn Fn(f32, f32, f32, f32, &mut Window, &mut gpui::App)>;

pub struct TerminalPaneCallbacks {
    pub on_focus: TerminalActionCallback,
    pub on_input: TerminalInputCallback,
    pub on_scroll: TerminalScrollCallback,
    pub on_thumb_drag_start: TerminalThumbDragStart,
    pub on_close: TerminalActionCallback,
    pub on_reconnect: TerminalActionCallback,
    pub on_toggle_maximize: Option<TerminalActionCallback>,
    pub on_toggle_broadcast_exclude: Option<TerminalActionCallback>,
}

/// Renders a single terminal pane (header + styled `libghostty-vt` grid + optional
/// connecting/disconnected footer matching `ui/01`, `03`, `04`, `05`, `06`, `08`, and `09`).
#[allow(clippy::too_many_arguments)]
pub fn render_terminal_pane(
    id_prefix: &str,
    pane: &PaneSession,
    focused: bool,
    is_maximized: bool,
    broadcast_active: bool,
    is_dragging_scrollbar: bool,
    theme: Theme,
    cb: TerminalPaneCallbacks,
) -> AnyElement {
    let dot_color = match pane.status {
        EntryRuntimeStatus::Running => theme.accent_green,
        EntryRuntimeStatus::Connecting | EntryRuntimeStatus::Disconnected => theme.status_amber,
        EntryRuntimeStatus::Stopped => theme.status_stopped,
    };

    let on_close_hdr = cb.on_close.clone();
    let on_close_ftr = cb.on_close;
    let on_reconnect = cb.on_reconnect;
    let on_focus = cb.on_focus;
    let on_scroll_wheel_cb = cb.on_scroll.clone();
    let on_scroll_page_up = cb.on_scroll.clone();
    let on_scroll_page_down = cb.on_scroll;
    let on_thumb_drag_start = cb.on_thumb_drag_start;
    let on_toggle_maximize = cb.on_toggle_maximize;
    let on_toggle_broadcast_exclude = cb.on_toggle_broadcast_exclude;

    let mut header_actions = div().flex().items_center().gap(px(4.0));

    if let Some(on_max) = on_toggle_maximize {
        header_actions = header_actions.child(
            div()
                .id(SharedString::from(format!("{id_prefix}-maximize")))
                .flex()
                .items_center()
                .justify_center()
                .w(px(20.0))
                .h(px(20.0))
                .rounded(px(4.0))
                .text_xs()
                .text_color(if is_maximized {
                    theme.accent_green
                } else {
                    theme.text_muted
                })
                .cursor_pointer()
                .hover(|s| s.bg(theme.bg_surface_hover).text_color(theme.text_primary))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    on_max(window, cx);
                })
                .child(if is_maximized { "⤡" } else { "⤢" }),
        );
    }

    header_actions = header_actions.child(
        div()
            .id(SharedString::from(format!("{id_prefix}-close")))
            .flex()
            .items_center()
            .justify_center()
            .w(px(20.0))
            .h(px(20.0))
            .rounded(px(4.0))
            .text_xs()
            .text_color(theme.text_muted)
            .cursor_pointer()
            .hover(|s| s.bg(theme.bg_surface_hover).text_color(theme.text_primary))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                on_close_hdr(window, cx);
            })
            .child("×"),
    );

    let show_broadcast_tag = broadcast_active
        && pane.status == EntryRuntimeStatus::Running
        && on_toggle_broadcast_exclude.is_some();

    let mut header_left = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_w(px(0.0))
        .child(div().w(px(7.0)).h(px(7.0)).rounded(px(999.0)).bg(dot_color))
        .child(
            div()
                .text_xs()
                .font_family("Menlo")
                .text_color(theme.text_secondary)
                .overflow_hidden()
                .whitespace_nowrap()
                .child(pane.host_display.clone()),
        );

    if show_broadcast_tag && let Some(on_toggle_ex) = on_toggle_broadcast_exclude {
        let excluded = pane.broadcast_excluded;
        header_left = header_left.child(
            div()
                .id(SharedString::from(format!("{id_prefix}-broadcast-tag")))
                .px(px(6.0))
                .py(px(1.5))
                .rounded(px(4.0))
                .text_xs()
                .font_family("Menlo")
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(!excluded, |el| {
                    el.bg(theme.accent_green_bg)
                        .text_color(theme.accent_green)
                        .child("BROADCAST")
                })
                .when(excluded, |el| {
                    el.bg(theme.bg_surface)
                        .text_color(theme.text_muted)
                        .line_through()
                        .child("EXCLUDED")
                })
                .hover(|s| s.opacity(0.85))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    on_toggle_ex(window, cx);
                }),
        );
    }

    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(32.0))
        .px(px(12.0))
        .bg(theme.bg_pane_header)
        .border_b_1()
        .border_color(theme.border_subtle)
        .child(header_left)
        .child(header_actions);

    let snap = &pane.snapshot;
    let has_overflow = snap.has_scroll_overflow();
    let mut rows_col = div()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .overflow_hidden()
        .pl(px(12.0))
        .pr(if has_overflow { px(18.0) } else { px(12.0) })
        .py(px(10.0))
        .font_family("Menlo")
        .text_xs()
        .line_height(px(18.0));

    let total_rows = snap.styled_rows.len().max(1);
    for row_idx in 0..total_rows {
        let is_cursor_row = snap.cursor_visible && snap.cursor_row as usize == row_idx;
        let runs = snap.styled_rows.get(row_idx);

        let mut row_div = div()
            .flex()
            .items_center()
            .min_h(px(18.0))
            .w_full()
            .whitespace_nowrap();

        let mut col_offset: usize = 0;

        if let Some(runs) = runs
            && !runs.is_empty()
        {
            for run in runs {
                let run_len = run.text.chars().count();
                if is_cursor_row
                    && (snap.cursor_col as usize) >= col_offset
                    && (snap.cursor_col as usize) < col_offset + run_len
                {
                    let split_at = snap.cursor_col as usize - col_offset;
                    let mut chars = run.text.chars();
                    let before: String = chars.by_ref().take(split_at).collect();
                    let cursor_ch = chars.next().unwrap_or(' ');
                    let after: String = chars.collect();

                    if !before.is_empty() {
                        row_div = row_div.child(render_styled_span(&before, run.style, theme));
                    }
                    row_div =
                        row_div.child(render_cursor_cell(id_prefix, cursor_ch, focused, theme));
                    if !after.is_empty() {
                        row_div = row_div.child(render_styled_span(&after, run.style, theme));
                    }
                } else {
                    row_div = row_div.child(render_styled_span(&run.text, run.style, theme));
                }
                col_offset += run_len;
            }
        }

        // If cursor sits past the trimmed end of the row, pad spaces up to cursor_col.
        if is_cursor_row && (snap.cursor_col as usize) >= col_offset {
            let pad = (snap.cursor_col as usize) - col_offset;
            if pad > 0 {
                row_div = row_div.child(div().child(" ".repeat(pad)));
            }
            row_div = row_div.child(render_cursor_cell(id_prefix, ' ', focused, theme));
        }

        rows_col = rows_col.child(row_div);
    }

    if let Some(err) = &pane.last_error {
        rows_col = rows_col.child(
            div()
                .mt(px(6.0))
                .text_xs()
                .font_family("Menlo")
                .text_color(theme.danger_red)
                .child(err.clone()),
        );
    }

    let footer: Option<AnyElement> = match pane.status {
        EntryRuntimeStatus::Connecting => Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .h(px(34.0))
                .px(px(12.0))
                .bg(theme.bg_pane_header)
                .border_t_1()
                .border_color(theme.border_subtle)
                .child(
                    div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(999.0))
                        .bg(theme.status_amber),
                )
                .child(div().text_xs().text_color(theme.text_secondary).child(
                    if pane.is_aws_preflight {
                        format!("Running {}...", pane.host_display)
                    } else {
                        format!("Connecting to {}...", pane.host_display)
                    },
                ))
                .into_any_element(),
        ),
        EntryRuntimeStatus::Disconnected => {
            let msg = if let Some(code) = pane.exit_code {
                if code == 0 {
                    "Session closed".to_string()
                } else {
                    format!("Could not connect (exit {code})")
                }
            } else {
                "Could not connect".to_string()
            };
            Some(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(40.0))
                    .px(px(12.0))
                    .bg(theme.bg_pane_header)
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded(px(999.0))
                                    .bg(theme.status_amber),
                            )
                            .child(div().text_xs().text_color(theme.text_secondary).child(msg)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-reconnect")))
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(px(6.0))
                                    .bg(theme.accent_green)
                                    .text_color(theme.text_on_accent)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.9))
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        cx.stop_propagation();
                                        on_reconnect(window, cx);
                                    })
                                    .child("↻  Reconnect"),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-close-footer")))
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(px(6.0))
                                    .bg(theme.bg_surface)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .text_xs()
                                    .text_color(theme.text_primary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.bg_surface_hover))
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        cx.stop_propagation();
                                        on_close_ftr(window, cx);
                                    })
                                    .child("Close"),
                            ),
                    )
                    .into_any_element(),
            )
        }
        _ => None,
    };

    div()
        .id(SharedString::from(format!("{id_prefix}-pane")))
        .flex()
        .flex_col()
        .flex_1()
        .size_full()
        .bg(theme.bg_terminal)
        .border_1()
        .border_color(if focused {
            theme.border_focused_pane
        } else {
            theme.border_subtle
        })
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            on_focus(window, cx);
        })
        .on_scroll_wheel(move |event: &ScrollWheelEvent, window, cx| {
            let dy = match event.delta {
                ScrollDelta::Lines(pt) => -pt.y.round() as isize,
                ScrollDelta::Pixels(pt) => -(f32::from(pt.y) / 18.0).round() as isize,
            };
            if dy != 0 {
                on_scroll_wheel_cb(dy, window, cx);
            }
        })
        .child(header)
        .child(
            div()
                .relative()
                .flex()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .overflow_hidden()
                .child(rows_col)
                .when(has_overflow, |el| {
                    let total = snap.scrollbar_total.max(1) as f32;
                    let len = snap.scrollbar_len.min(snap.scrollbar_total).max(1) as f32;
                    let max_offset = snap.scrollbar_total.saturating_sub(snap.scrollbar_len) as f32;
                    let offset = (snap.scrollbar_offset as f32).min(max_offset);
                    let thumb_frac = (len / total).clamp(0.08, 1.0);
                    let remaining_frac = (1.0 - thumb_frac).max(0.0);
                    let top_frac = if max_offset > 0.0 {
                        (offset / max_offset) * remaining_frac
                    } else {
                        remaining_frac
                    };
                    let bottom_frac = (remaining_frac - top_frac).max(0.0);
                    let page_rows = (snap.rows.max(4) as isize).saturating_sub(2);
                    let track_height = Rc::new(Cell::new(
                        ((snap.rows.max(1) as f32) * 18.0 + 12.0).max(24.0),
                    ));
                    let track_height_measure = Rc::clone(&track_height);

                    el.child(
                        div()
                            .id(SharedString::from(format!("{id_prefix}-scrollbar")))
                            .relative()
                            .absolute()
                            .top(px(4.0))
                            .bottom(px(4.0))
                            .right(px(3.0))
                            .w(px(8.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .rounded(px(999.0))
                            .bg(theme.bg_pane_header)
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        track_height_measure
                                            .set(f32::from(bounds.size.height).max(1.0));
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-sb-up")))
                                    .w_full()
                                    .h(gpui::relative(top_frac))
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        cx.stop_propagation();
                                        on_scroll_page_up(-page_rows, window, cx);
                                    }),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-sb-thumb")))
                                    .w(px(5.0))
                                    .h(gpui::relative(thumb_frac))
                                    .rounded(px(999.0))
                                    .cursor_pointer()
                                    .bg(if is_dragging_scrollbar {
                                        theme.text_primary
                                    } else {
                                        theme.text_muted
                                    })
                                    .hover(|s| s.bg(theme.text_primary))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        move |event: &MouseDownEvent, window, cx| {
                                            cx.stop_propagation();
                                            let travel_px =
                                                (track_height.get() * remaining_frac).max(1.0);
                                            on_thumb_drag_start(
                                                f32::from(event.position.y),
                                                offset,
                                                max_offset,
                                                travel_px,
                                                window,
                                                cx,
                                            );
                                        },
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-sb-down")))
                                    .w_full()
                                    .h(gpui::relative(bottom_frac))
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        cx.stop_propagation();
                                        on_scroll_page_down(page_rows, window, cx);
                                    }),
                            ),
                    )
                }),
        )
        .children(footer)
        .into_any_element()
}

fn render_styled_span(text: &str, style: CellStyle, theme: Theme) -> AnyElement {
    let mut fg = style
        .fg
        .map(|c| rgb(c.to_u32()))
        .unwrap_or(theme.text_primary);
    let mut bg = style.bg.map(|c| rgb(c.to_u32()));

    if style.inverse {
        let orig_fg = fg;
        fg = bg.unwrap_or(theme.bg_terminal);
        bg = Some(orig_fg);
    }

    let mut span = div().text_color(fg).whitespace_nowrap();
    if let Some(bg_col) = bg {
        span = span.bg(bg_col);
    }
    if style.bold {
        span = span.font_weight(FontWeight::BOLD);
    }
    if style.italic {
        span = span.italic();
    }
    if style.faint {
        span = span.opacity(0.6);
    }
    if style.underline {
        span = span.underline();
    }
    let _ = FontStyle::Normal;
    span.child(text.to_string()).into_any_element()
}

fn render_cursor_cell(id_prefix: &str, ch: char, focused: bool, theme: Theme) -> AnyElement {
    let s = ch.to_string();
    if focused {
        div()
            .bg(theme.text_primary)
            .text_color(theme.bg_terminal)
            .min_w(px(7.5))
            .child(s)
            .with_animation(
                SharedString::from(format!("{id_prefix}-cursor-pulse")),
                Animation::new(Duration::from_millis(1050))
                    .repeat()
                    .with_easing(pulsating_between(0.2, 1.0)),
                |el, opacity| el.opacity(opacity),
            )
            .into_any_element()
    } else {
        div()
            .border_1()
            .border_color(theme.text_muted)
            .text_color(theme.text_primary)
            .min_w(px(7.5))
            .child(s)
            .into_any_element()
    }
}

/// Encodes a GPUI `KeyDownEvent` into PTY input bytes, handling `⌘C`/`⌘V` clipboard
/// integration (via `libghostty-vt` paste encoding), Ctrl+letter, arrows, and standard keys.
pub fn encode_key_event(
    event: &KeyDownEvent,
    visible_text: &str,
    bracketed_paste: bool,
    cx: &mut gpui::App,
) -> Option<Vec<u8>> {
    let ks = &event.keystroke;

    // Platform shortcuts (⌘C copy, ⌘V safe paste)
    if ks.modifiers.platform {
        match ks.key.as_str() {
            "c" => {
                cx.write_to_clipboard(ClipboardItem::new_string(visible_text.to_string()));
                return None;
            }
            "v" => {
                if let Some(item) = cx.read_from_clipboard()
                    && let Some(text) = item.text()
                {
                    return Some(encode_paste(&text, bracketed_paste));
                }
                return None;
            }
            _ => return None,
        }
    }

    // Control + ASCII letter -> 0x01..0x1A
    if ks.modifiers.control && ks.key.len() == 1 {
        let b = ks.key.as_bytes()[0].to_ascii_lowercase();
        if b.is_ascii_lowercase() {
            return Some(vec![b - b'a' + 1]);
        }
        if b == b'[' {
            return Some(vec![0x1b]);
        }
        if b == b'\\' {
            return Some(vec![0x1c]);
        }
        if b == b']' {
            return Some(vec![0x1d]);
        }
    }

    match ks.key.as_str() {
        "enter" => Some(b"\r".to_vec()),
        "backspace" => Some(vec![0x7f]),
        "tab" => {
            if ks.modifiers.shift {
                Some(b"\x1b[Z".to_vec())
            } else {
                Some(b"\t".to_vec())
            }
        }
        "escape" => Some(vec![0x1b]),
        "up" => Some(b"\x1b[A".to_vec()),
        "down" => Some(b"\x1b[B".to_vec()),
        "right" => Some(b"\x1b[C".to_vec()),
        "left" => Some(b"\x1b[D".to_vec()),
        "home" => Some(b"\x1b[H".to_vec()),
        "end" => Some(b"\x1b[F".to_vec()),
        "delete" => Some(b"\x1b[3~".to_vec()),
        "pageup" => Some(b"\x1b[5~".to_vec()),
        "pagedown" => Some(b"\x1b[6~".to_vec()),
        _ => ks
            .key_char
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| s.as_bytes().to_vec()),
    }
}
