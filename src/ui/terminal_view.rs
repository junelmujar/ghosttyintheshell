use crate::session::PaneSession;
use crate::terminal::{CellStyle, encode_paste};
use crate::theme::Theme;
use crate::ui::header::EntryRuntimeStatus;
use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, ClipboardItem, FontStyle, FontWeight,
    KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, ScrollDelta, ScrollWheelEvent,
    SharedString, TextRun, Window, canvas, div, prelude::*, pulsating_between, px, rgb,
};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

const TERM_PAD_X: f32 = 12.0;
const TERM_PAD_Y: f32 = 10.0;
const TERM_ROW_H: f32 = 18.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct TerminalCellPos {
    pub row: usize,
    pub col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSelection {
    pub anchor: TerminalCellPos,
    pub head: TerminalCellPos,
}

impl TerminalSelection {
    pub fn normalized(&self) -> (TerminalCellPos, TerminalCellPos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn row_col_range(&self, row: usize, row_len: usize) -> Option<Range<usize>> {
        if self.is_empty() {
            return None;
        }
        let (start, end) = self.normalized();
        if row < start.row || row > end.row {
            return None;
        }
        if start.row == end.row {
            let s = start.col.min(row_len);
            let e = end.col.min(row_len);
            return (s < e).then_some(s..e);
        }
        if row == start.row {
            let s = start.col.min(row_len);
            (s < row_len).then_some(s..row_len)
        } else if row == end.row {
            let e = end.col.min(row_len);
            (e > 0).then_some(0..e)
        } else {
            (row_len > 0).then_some(0..row_len)
        }
    }

    pub fn extract_text(&self, lines: &[String]) -> String {
        if self.is_empty() || lines.is_empty() {
            return String::new();
        }
        let (start, end) = self.normalized();
        let last_row = end.row.min(lines.len().saturating_sub(1));
        if start.row > last_row {
            return String::new();
        }
        if start.row == last_row {
            let line = &lines[start.row];
            return slice_chars(line, start.col, end.col);
        }
        let mut out = Vec::with_capacity(last_row - start.row + 1);
        for (idx, line) in lines.iter().enumerate().take(last_row + 1).skip(start.row) {
            let char_len = line.chars().count();
            if idx == start.row {
                out.push(slice_chars(line, start.col, char_len));
            } else if idx == last_row {
                out.push(slice_chars(line, 0, end.col));
            } else {
                out.push(line.clone());
            }
        }
        out.join("\n")
    }
}

fn slice_chars(s: &str, start_col: usize, end_col: usize) -> String {
    if start_col >= end_col {
        return String::new();
    }
    s.chars()
        .skip(start_col)
        .take(end_col - start_col)
        .collect()
}

pub fn terminal_cell_for_point(
    pos: Point<Pixels>,
    grid_origin: Point<Pixels>,
    cell_w: f32,
    total_rows: usize,
    max_cols: usize,
) -> TerminalCellPos {
    let rel_x = (f32::from(pos.x - grid_origin.x) - TERM_PAD_X).max(0.0);
    let rel_y = (f32::from(pos.y - grid_origin.y) - TERM_PAD_Y).max(0.0);
    let row = ((rel_y / TERM_ROW_H).floor() as usize).min(total_rows.saturating_sub(1));
    let col = ((rel_x / cell_w.max(1.0)).round() as usize).min(max_cols);
    TerminalCellPos { row, col }
}

pub fn terminal_word_range(line: &str, col: usize) -> Range<usize> {
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return 0..0;
    }
    let idx = col.min(chars.len().saturating_sub(1));
    let is_sep = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | ',' | ';'
            )
    };
    if is_sep(chars[idx]) {
        return idx..(idx + 1);
    }
    let mut start = idx;
    while start > 0 && !is_sep(chars[start - 1]) {
        start -= 1;
    }
    let mut end = idx + 1;
    while end < chars.len() && !is_sep(chars[end]) {
        end += 1;
    }
    start..end
}

#[derive(Debug, Clone, Copy)]
pub struct TerminalSelectionStart {
    pub grid_origin: Point<Pixels>,
    pub cell_w: f32,
    pub total_rows: usize,
    pub max_cols: usize,
    pub position: Point<Pixels>,
    pub click_count: usize,
    pub shift: bool,
}

pub type TerminalInputCallback = Rc<dyn Fn(Vec<u8>, &mut Window, &mut gpui::App)>;
pub type TerminalScrollCallback = Rc<dyn Fn(isize, &mut Window, &mut gpui::App)>;
pub type TerminalActionCallback = Rc<dyn Fn(&mut Window, &mut gpui::App)>;
pub type TerminalThumbDragStart = Rc<dyn Fn(f32, f32, f32, f32, &mut Window, &mut gpui::App)>;
pub type TerminalSelectionStartCallback =
    Rc<dyn Fn(TerminalSelectionStart, &mut Window, &mut gpui::App)>;

pub struct TerminalPaneCallbacks {
    pub on_focus: TerminalActionCallback,
    pub on_input: TerminalInputCallback,
    pub on_scroll: TerminalScrollCallback,
    pub on_thumb_drag_start: TerminalThumbDragStart,
    pub on_selection_start: TerminalSelectionStartCallback,
    pub on_close: TerminalActionCallback,
    pub on_reconnect: TerminalActionCallback,
    pub on_toggle_maximize: Option<TerminalActionCallback>,
    pub on_toggle_broadcast_exclude: Option<TerminalActionCallback>,
}

fn measure_terminal_cell_width(window: &Window) -> f32 {
    let mut font = window.text_style().font();
    font.family = "Menlo".into();
    let font_size = window.rem_size() * 0.75;
    let sample = "MMMMMMMMMM";
    let run = TextRun {
        len: sample.len(),
        font,
        color: gpui::white(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped =
        window
            .text_system()
            .shape_line(SharedString::from(sample), font_size, &[run], None);
    let w = f32::from(shaped.width) / 10.0;
    if w > 1.0 { w } else { 7.2 }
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
    selection: Option<TerminalSelection>,
    theme: Theme,
    window: &Window,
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
    let on_selection_start = cb.on_selection_start;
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
    let total_rows = snap.styled_rows.len().max(1);
    let max_cols = snap.cols.max(1) as usize;
    let cell_w = measure_terminal_cell_width(window);
    let grid_bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::new(Cell::new(None));
    let grid_bounds_measure = Rc::clone(&grid_bounds);

    let mut rows_col = div()
        .id(SharedString::from(format!("{id_prefix}-grid")))
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .overflow_hidden()
        .pl(px(TERM_PAD_X))
        .pr(if has_overflow {
            px(18.0)
        } else {
            px(TERM_PAD_X)
        })
        .py(px(TERM_PAD_Y))
        .font_family("Menlo")
        .text_xs()
        .line_height(px(TERM_ROW_H))
        .cursor_text()
        .child(
            canvas(
                move |bounds, _, _| {
                    grid_bounds_measure.set(Some(bounds));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .on_mouse_down(
            MouseButton::Left,
            move |event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let origin = grid_bounds
                    .get()
                    .map(|b| b.origin)
                    .unwrap_or(event.position);
                on_selection_start(
                    TerminalSelectionStart {
                        grid_origin: origin,
                        cell_w,
                        total_rows,
                        max_cols,
                        position: event.position,
                        click_count: event.click_count,
                        shift: event.modifiers.shift,
                    },
                    window,
                    cx,
                );
            },
        );

    for row_idx in 0..total_rows {
        let is_cursor_row = snap.cursor_visible && snap.cursor_row as usize == row_idx;
        let runs = snap.styled_rows.get(row_idx);
        let row_char_len: usize = runs
            .map(|rs| rs.iter().map(|r| r.text.chars().count()).sum())
            .unwrap_or(0);
        let sel_range = selection.and_then(|s| s.row_col_range(row_idx, row_char_len));

        let mut row_div = div()
            .flex()
            .items_center()
            .min_h(px(TERM_ROW_H))
            .w_full()
            .whitespace_nowrap();

        let mut col_offset: usize = 0;

        if let Some(runs) = runs
            && !runs.is_empty()
        {
            for run in runs {
                let chars: Vec<char> = run.text.chars().collect();
                let run_len = chars.len();
                let run_end = col_offset + run_len;

                let mut splits = vec![col_offset, run_end];
                if let Some(ref sr) = sel_range {
                    if sr.start > col_offset && sr.start < run_end {
                        splits.push(sr.start);
                    }
                    if sr.end > col_offset && sr.end < run_end {
                        splits.push(sr.end);
                    }
                }
                if is_cursor_row {
                    let cc = snap.cursor_col as usize;
                    if cc >= col_offset && cc < run_end {
                        splits.push(cc);
                        if cc + 1 < run_end {
                            splits.push(cc + 1);
                        }
                    }
                }
                splits.sort_unstable();
                splits.dedup();

                for pair in splits.windows(2) {
                    let seg_start = pair[0];
                    let seg_end = pair[1];
                    if seg_start >= seg_end {
                        continue;
                    }
                    let local_s = seg_start - col_offset;
                    let local_e = seg_end - col_offset;
                    if is_cursor_row
                        && seg_start == snap.cursor_col as usize
                        && seg_end == seg_start + 1
                    {
                        row_div = row_div.child(render_cursor_cell(
                            id_prefix,
                            chars[local_s],
                            focused,
                            theme,
                        ));
                    } else {
                        let seg_text: String = chars[local_s..local_e].iter().collect();
                        let selected = sel_range
                            .as_ref()
                            .is_some_and(|sr| seg_start >= sr.start && seg_end <= sr.end);
                        row_div = row_div
                            .child(render_styled_span(&seg_text, run.style, selected, theme));
                    }
                }
                col_offset = run_end;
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

fn render_styled_span(text: &str, style: CellStyle, selected: bool, theme: Theme) -> AnyElement {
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
    if selected {
        bg = Some(theme.accent_green_bg);
        fg = theme.text_primary;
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    #[test]
    fn terminal_selection_extracts_single_and_multiline_text() {
        let lines = vec![
            "aws ssm start-session --target i-0123456".to_string(),
            "Connected to worker-01.prod.internal".to_string(),
            "$ ls -la".to_string(),
        ];

        // Reversed single-line selection
        let single = TerminalSelection {
            anchor: TerminalCellPos { row: 0, col: 39 },
            head: TerminalCellPos { row: 0, col: 31 },
        };
        assert_eq!(single.extract_text(&lines), "i-012345");
        assert_eq!(single.row_col_range(0, 40), Some(31..39));
        assert_eq!(single.row_col_range(1, 36), None);

        // Multi-line selection
        let multi = TerminalSelection {
            anchor: TerminalCellPos { row: 0, col: 31 },
            head: TerminalCellPos { row: 2, col: 4 },
        };
        assert_eq!(
            multi.extract_text(&lines),
            "i-0123456\nConnected to worker-01.prod.internal\n$ ls"
        );
        assert_eq!(multi.row_col_range(0, 40), Some(31..40));
        assert_eq!(multi.row_col_range(1, 36), Some(0..36));
        assert_eq!(multi.row_col_range(2, 8), Some(0..4));
    }

    #[test]
    fn terminal_word_range_selects_identifiers_and_hostnames() {
        let line = "ssh ops@worker-01.prod.internal --target i-0abc123";
        assert_eq!(terminal_word_range(line, 12), 4..31);
        assert_eq!(terminal_word_range(line, 44), 41..50);
        assert_eq!(terminal_word_range(line, 3), 3..4);
    }

    #[test]
    fn terminal_cell_for_point_maps_padding_and_clamps() {
        let origin = point(px(100.0), px(50.0));
        let pos = point(px(100.0 + 12.0 + 7.2 * 5.0), px(50.0 + 10.0 + 18.0 * 2.4));
        assert_eq!(
            terminal_cell_for_point(pos, origin, 7.2, 24, 80),
            TerminalCellPos { row: 2, col: 5 }
        );
        // Clamps above/left to (0, 0)
        assert_eq!(
            terminal_cell_for_point(point(px(0.0), px(0.0)), origin, 7.2, 24, 80),
            TerminalCellPos { row: 0, col: 0 }
        );
    }
}
