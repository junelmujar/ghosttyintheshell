use crate::theme::Theme;
use gpui::{
    Animation, AnimationExt, Bounds, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollDelta, ScrollWheelEvent, SharedString, TextRun, Window, canvas, div, prelude::*,
    pulsating_between, px,
};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const TEXT_PAD_X: f32 = 10.0;
const TEXT_PAD_Y: f32 = 7.0;
const FONT_SIZE_PX: f32 = 14.0;
const LINE_HEIGHT_PX: f32 = 18.0;

fn next_input_id() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone)]
pub enum TextInputEvent {
    Changed(String),
    Submitted,
    Pasted(String),
}

/// Single- or multi-line GPUI text input with mouse cursor positioning, drag/double/triple-click
/// selection, keyboard selection (`Shift+Arrows`, `⌘A`, `⌥Arrows`, `⌘Arrows`), clipboard
/// copy/cut/paste, deterministic horizontal/vertical scrolling with caret auto-follow, pulsing
/// caret, and paste interception (for `user@host:port` parsing).
pub struct TextInput {
    id: usize,
    focus_handle: FocusHandle,
    scroll_x: Cell<f32>,
    scroll_y: Cell<f32>,
    scroll_cursor_into_view: Cell<bool>,
    value: String,
    cursor_byte: usize,
    selection_anchor: Option<usize>,
    is_dragging: bool,
    last_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    placeholder: SharedString,
    multiline: bool,
    monospace: bool,
    intercept_paste: bool,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            id: next_input_id(),
            focus_handle: cx.focus_handle(),
            scroll_x: Cell::new(0.0),
            scroll_y: Cell::new(0.0),
            scroll_cursor_into_view: Cell::new(false),
            value: String::new(),
            cursor_byte: 0,
            selection_anchor: None,
            is_dragging: false,
            last_bounds: Rc::new(Cell::new(None)),
            placeholder: placeholder.into(),
            multiline: false,
            monospace: false,
            intercept_paste: false,
        }
    }

    pub fn with_value(mut self, value: impl Into<String>) -> Self {
        self.value = value.into();
        self.cursor_byte = self.value.len();
        self.selection_anchor = None;
        self
    }

    pub fn multiline(mut self, multiline: bool) -> Self {
        self.multiline = multiline;
        self
    }

    pub fn monospace(mut self, monospace: bool) -> Self {
        self.monospace = monospace;
        self
    }

    pub fn intercept_paste(mut self, intercept: bool) -> Self {
        self.intercept_paste = intercept;
        self
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn set_value(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.value = value.into();
        self.cursor_byte = self.value.len();
        self.selection_anchor = None;
        self.scroll_cursor_into_view.set(true);
        cx.notify();
    }

    /// Focuses this input and schedules scrolling the caret into view on the next paint.
    pub fn focus_and_reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle);
        self.scroll_cursor_into_view.set(true);
        cx.notify();
    }

    /// Returns the most recently painted window bounds of this input, if laid out.
    pub fn last_bounds(&self) -> Option<Bounds<Pixels>> {
        self.last_bounds.get()
    }

    /// Returns the ordered non-empty selected byte range, if any.
    pub fn selected_range(&self) -> Option<Range<usize>> {
        let anchor = self.clamp_byte(self.selection_anchor?);
        let cursor = self.clamp_cursor();
        if anchor == cursor {
            None
        } else if anchor < cursor {
            Some(anchor..cursor)
        } else {
            Some(cursor..anchor)
        }
    }

    fn selected_text(&self) -> Option<&str> {
        let range = self.selected_range()?;
        self.value.get(range)
    }

    fn delete_selection_raw(&mut self) -> bool {
        if let Some(range) = self.selected_range() {
            self.value.drain(range.clone());
            self.cursor_byte = range.start;
            self.selection_anchor = None;
            true
        } else {
            self.selection_anchor = None;
            false
        }
    }

    pub fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let filtered: String = if self.multiline {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text.chars().filter(|&c| c != '\n' && c != '\r').collect()
        };
        let had_selection = self.delete_selection_raw();
        if filtered.is_empty() {
            if had_selection {
                self.scroll_cursor_into_view.set(true);
                cx.emit(TextInputEvent::Changed(self.value.clone()));
                cx.notify();
            }
            return;
        }
        let pos = self.clamp_cursor();
        self.value.insert_str(pos, &filtered);
        self.cursor_byte = pos + filtered.len();
        self.selection_anchor = None;
        self.scroll_cursor_into_view.set(true);
        cx.emit(TextInputEvent::Changed(self.value.clone()));
        cx.notify();
    }

    fn clamp_byte(&self, raw: usize) -> usize {
        let mut idx = raw.min(self.value.len());
        while idx > 0 && !self.value.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    }

    fn clamp_cursor(&self) -> usize {
        self.clamp_byte(self.cursor_byte)
    }

    fn prev_char_boundary(&self, idx: usize) -> usize {
        if idx == 0 {
            return 0;
        }
        self.value[..idx]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn next_char_boundary(&self, idx: usize) -> usize {
        if idx >= self.value.len() {
            return self.value.len();
        }
        self.value[idx..]
            .chars()
            .next()
            .map(|c| idx + c.len_utf8())
            .unwrap_or(self.value.len())
    }

    fn prev_word_boundary(&self, idx: usize) -> usize {
        let mut i = self.clamp_byte(idx);
        while i > 0 {
            let p = self.prev_char_boundary(i);
            let ch = self.value[p..i].chars().next().unwrap_or(' ');
            if !ch.is_whitespace() {
                break;
            }
            i = p;
        }
        while i > 0 {
            let p = self.prev_char_boundary(i);
            let ch = self.value[p..i].chars().next().unwrap_or(' ');
            if ch.is_whitespace() || is_word_sep(ch) {
                if i == idx {
                    i = p;
                }
                break;
            }
            i = p;
        }
        i
    }

    fn next_word_boundary(&self, idx: usize) -> usize {
        let mut i = self.clamp_byte(idx);
        let len = self.value.len();
        while i < len {
            let n = self.next_char_boundary(i);
            let ch = self.value[i..n].chars().next().unwrap_or(' ');
            if !ch.is_whitespace() {
                break;
            }
            i = n;
        }
        while i < len {
            let n = self.next_char_boundary(i);
            let ch = self.value[i..n].chars().next().unwrap_or(' ');
            if ch.is_whitespace() || is_word_sep(ch) {
                if i == idx {
                    i = n;
                }
                break;
            }
            i = n;
        }
        i
    }

    fn line_start_at(&self, idx: usize) -> usize {
        let pos = self.clamp_byte(idx);
        self.value[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0)
    }

    fn line_end_at(&self, idx: usize) -> usize {
        let pos = self.clamp_byte(idx);
        self.value[pos..]
            .find('\n')
            .map(|rel| pos + rel)
            .unwrap_or(self.value.len())
    }

    fn word_range_at(&self, idx: usize) -> Range<usize> {
        let pos = self.clamp_byte(idx);
        if self.value.is_empty() {
            return 0..0;
        }
        let mut start = pos;
        while start > 0 {
            let p = self.prev_char_boundary(start);
            let ch = self.value[p..start].chars().next().unwrap_or(' ');
            if ch.is_whitespace() || is_word_sep(ch) {
                break;
            }
            start = p;
        }
        let mut end = pos;
        while end < self.value.len() {
            let n = self.next_char_boundary(end);
            let ch = self.value[end..n].chars().next().unwrap_or(' ');
            if ch.is_whitespace() || is_word_sep(ch) {
                break;
            }
            end = n;
        }
        if start == end && pos < self.value.len() {
            return pos..self.next_char_boundary(pos);
        }
        start..end
    }

    fn move_cursor(&mut self, next: usize, extend_selection: bool) {
        let cur = self.clamp_cursor();
        let next = self.clamp_byte(next);
        if extend_selection {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(cur);
            }
            self.cursor_byte = next;
            if self.selection_anchor == Some(self.cursor_byte) {
                self.selection_anchor = None;
            }
        } else {
            self.cursor_byte = next;
            self.selection_anchor = None;
        }
        self.scroll_cursor_into_view.set(true);
    }

    fn move_vertical(&mut self, delta_lines: isize, extend_selection: bool) {
        if !self.multiline {
            let target = if delta_lines < 0 { 0 } else { self.value.len() };
            self.move_cursor(target, extend_selection);
            return;
        }
        let pos = self.clamp_cursor();
        let lines = line_ranges(&self.value);
        let cur_line_idx = lines
            .iter()
            .position(|r| pos >= r.start && pos <= r.end)
            .unwrap_or(0);
        let cur_col = self.value[lines[cur_line_idx].start..pos].chars().count();
        let target_idx =
            (cur_line_idx as isize + delta_lines).clamp(0, (lines.len() - 1) as isize) as usize;
        let target_range = &lines[target_idx];
        let target_slice = &self.value[target_range.clone()];
        let byte_in_line = target_slice
            .char_indices()
            .nth(cur_col)
            .map(|(i, _)| i)
            .unwrap_or(target_slice.len());
        self.move_cursor(target_range.start + byte_in_line, extend_selection);
    }

    fn shape_text_line(&self, line_str: &str, window: &Window) -> gpui::ShapedLine {
        let mut font = window.text_style().font();
        if self.monospace {
            font.family = "Menlo".into();
        }
        let run = TextRun {
            len: line_str.len(),
            font,
            color: gpui::white(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window.text_system().shape_line(
            SharedString::from(line_str.to_string()),
            px(FONT_SIZE_PX),
            &[run],
            None,
        )
    }

    fn max_scroll_bounds(&self, window: &Window) -> (f32, f32) {
        let Some(bounds) = self.last_bounds.get() else {
            return (0.0, 0.0);
        };
        let inner_w = (f32::from(bounds.size.width) - 2.0 * TEXT_PAD_X).max(20.0);
        let inner_h = (f32::from(bounds.size.height) - 2.0 * TEXT_PAD_Y).max(LINE_HEIGHT_PX);

        let lines = line_ranges(&self.value);
        let max_line_w = lines
            .iter()
            .map(|r| {
                let s = &self.value[r.clone()];
                if s.is_empty() {
                    0.0
                } else {
                    f32::from(self.shape_text_line(s, window).width)
                }
            })
            .fold(0.0f32, f32::max);

        let max_x = (max_line_w - inner_w + 18.0).max(0.0);
        let max_y = if self.multiline {
            let content_h = (lines.len() as f32) * LINE_HEIGHT_PX;
            (content_h - inner_h).max(0.0)
        } else {
            0.0
        };
        (max_x, max_y)
    }

    fn ensure_cursor_visible(&self, window: &Window) {
        let Some(bounds) = self.last_bounds.get() else {
            return;
        };
        let inner_w = (f32::from(bounds.size.width) - 2.0 * TEXT_PAD_X).max(20.0);
        let inner_h = (f32::from(bounds.size.height) - 2.0 * TEXT_PAD_Y).max(LINE_HEIGHT_PX);

        let pos = self.clamp_cursor();
        let lines = line_ranges(&self.value);
        let cur_line_idx = lines
            .iter()
            .position(|r| pos >= r.start && pos <= r.end)
            .unwrap_or(0);
        let range = &lines[cur_line_idx];
        let line_str = &self.value[range.clone()];
        let local_idx = pos.saturating_sub(range.start).min(line_str.len());

        let (caret_x, line_w) = if line_str.is_empty() {
            (0.0, 0.0)
        } else {
            let shaped = self.shape_text_line(line_str, window);
            (
                f32::from(shaped.x_for_index(local_idx)),
                f32::from(shaped.width),
            )
        };
        let caret_y = (cur_line_idx as f32) * LINE_HEIGHT_PX;

        let max_x = (line_w - inner_w + 18.0).max(0.0);
        let mut sx = self.scroll_x.get().clamp(0.0, max_x);
        if caret_x < sx + 4.0 {
            sx = (caret_x - 12.0).max(0.0);
        } else if caret_x > sx + inner_w - 8.0 {
            sx = (caret_x - inner_w + 18.0).clamp(0.0, max_x);
        }
        self.scroll_x.set(sx);

        if self.multiline {
            let content_h = (lines.len() as f32) * LINE_HEIGHT_PX;
            let max_y = (content_h - inner_h).max(0.0);
            let mut sy = self.scroll_y.get().clamp(0.0, max_y);
            if caret_y < sy {
                sy = caret_y;
            } else if caret_y + LINE_HEIGHT_PX > sy + inner_h {
                sy = (caret_y + LINE_HEIGHT_PX - inner_h).clamp(0.0, max_y);
            }
            self.scroll_y.set(sy);
        } else {
            self.scroll_y.set(0.0);
        }
    }

    fn byte_index_for_point(&self, pos: Point<Pixels>, window: &Window) -> usize {
        let Some(bounds) = self.last_bounds.get() else {
            return self.value.len();
        };
        if self.value.is_empty() {
            return 0;
        }
        let rel_x =
            px((f32::from(pos.x - bounds.origin.x) - TEXT_PAD_X + self.scroll_x.get()).max(0.0));
        let rel_y =
            (f32::from(pos.y - bounds.origin.y) - TEXT_PAD_Y + self.scroll_y.get()).max(0.0);

        let lines = line_ranges(&self.value);
        let line_idx = if self.multiline {
            ((rel_y / LINE_HEIGHT_PX).floor() as usize).min(lines.len().saturating_sub(1))
        } else {
            0
        };
        let range = &lines[line_idx];
        let line_str = &self.value[range.clone()];
        if line_str.is_empty() {
            return range.start;
        }

        let shaped = self.shape_text_line(line_str, window);
        let local_idx = shaped.closest_index_for_x(rel_x).min(line_str.len());
        self.clamp_byte(range.start + local_idx)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        let idx = self.byte_index_for_point(event.position, window);

        match event.click_count {
            0 | 1 => {
                if event.modifiers.shift {
                    self.move_cursor(idx, true);
                } else {
                    self.cursor_byte = idx;
                    self.selection_anchor = None;
                    self.scroll_cursor_into_view.set(true);
                }
                self.is_dragging = true;
            }
            2 => {
                let word = self.word_range_at(idx);
                self.selection_anchor = if word.start == word.end {
                    None
                } else {
                    Some(word.start)
                };
                self.cursor_byte = word.end;
                self.scroll_cursor_into_view.set(true);
                self.is_dragging = false;
            }
            _ => {
                let start = if self.multiline {
                    self.line_start_at(idx)
                } else {
                    0
                };
                let end = if self.multiline {
                    self.line_end_at(idx)
                } else {
                    self.value.len()
                };
                self.selection_anchor = if start == end { None } else { Some(start) };
                self.cursor_byte = end;
                self.scroll_cursor_into_view.set(true);
                self.is_dragging = false;
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_dragging {
            return;
        }
        if !event.dragging() {
            self.is_dragging = false;
            return;
        }
        let idx = self.byte_index_for_point(event.position, window);
        if self.cursor_byte != idx {
            self.move_cursor(idx, true);
            cx.notify();
        }
    }

    fn on_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.is_dragging = false;
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (dx, dy) = match event.delta {
            ScrollDelta::Lines(pt) => (-pt.x * 24.0, -pt.y * LINE_HEIGHT_PX),
            ScrollDelta::Pixels(pt) => (-f32::from(pt.x), -f32::from(pt.y)),
        };
        let (max_x, max_y) = self.max_scroll_bounds(window);
        let prev_x = self.scroll_x.get();
        let prev_y = self.scroll_y.get();

        // For single-line inputs, allow horizontal wheel OR Shift+vertical wheel to scroll horizontally.
        let eff_dx = if !self.multiline && dx.abs() < 0.01 && event.modifiers.shift {
            dy
        } else {
            dx
        };
        let next_x = (prev_x + eff_dx).clamp(0.0, max_x);
        let next_y = if self.multiline {
            (prev_y + dy).clamp(0.0, max_y)
        } else {
            0.0
        };

        if (next_x - prev_x).abs() > 0.1 || (next_y - prev_y).abs() > 0.1 {
            self.scroll_x.set(next_x);
            self.scroll_y.set(next_y);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let cmd = ks.modifiers.platform || ks.modifiers.control;
        let alt = ks.modifiers.alt;
        let shift = ks.modifiers.shift;

        if cmd {
            match ks.key.as_str() {
                "v" => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(text) = item.text()
                    {
                        if self.intercept_paste {
                            cx.emit(TextInputEvent::Pasted(text.clone()));
                        } else {
                            self.insert_text(&text, cx);
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                "c" => {
                    let to_copy = self.selected_text().unwrap_or(&self.value).to_string();
                    if !to_copy.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(to_copy));
                    }
                    cx.stop_propagation();
                    return;
                }
                "x" => {
                    if let Some(range) = self.selected_range() {
                        let cut = self.value[range.clone()].to_string();
                        cx.write_to_clipboard(ClipboardItem::new_string(cut));
                        self.value.drain(range.clone());
                        self.cursor_byte = range.start;
                        self.selection_anchor = None;
                        self.scroll_cursor_into_view.set(true);
                        cx.emit(TextInputEvent::Changed(self.value.clone()));
                        cx.notify();
                    } else if !self.value.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(self.value.clone()));
                        self.value.clear();
                        self.cursor_byte = 0;
                        self.selection_anchor = None;
                        self.scroll_x.set(0.0);
                        self.scroll_y.set(0.0);
                        cx.emit(TextInputEvent::Changed(String::new()));
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "a" => {
                    if !self.value.is_empty() {
                        self.selection_anchor = Some(0);
                        self.cursor_byte = self.value.len();
                        self.scroll_cursor_into_view.set(true);
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "left" => {
                    let target = self.line_start_at(self.clamp_cursor());
                    self.move_cursor(target, shift);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    let target = self.line_end_at(self.clamp_cursor());
                    self.move_cursor(target, shift);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "up" => {
                    self.move_cursor(0, shift);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "down" => {
                    self.move_cursor(self.value.len(), shift);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    if self.delete_selection_raw() {
                        self.scroll_cursor_into_view.set(true);
                        cx.emit(TextInputEvent::Changed(self.value.clone()));
                        cx.notify();
                    } else {
                        let pos = self.clamp_cursor();
                        let start = self.line_start_at(pos);
                        if pos > start {
                            self.value.drain(start..pos);
                            self.cursor_byte = start;
                            self.scroll_cursor_into_view.set(true);
                            cx.emit(TextInputEvent::Changed(self.value.clone()));
                            cx.notify();
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            }
        }

        match ks.key.as_str() {
            "backspace" => {
                if self.delete_selection_raw() {
                    self.scroll_cursor_into_view.set(true);
                    cx.emit(TextInputEvent::Changed(self.value.clone()));
                    cx.notify();
                } else {
                    let pos = self.clamp_cursor();
                    if pos > 0 {
                        let prev = if alt {
                            self.prev_word_boundary(pos)
                        } else {
                            self.prev_char_boundary(pos)
                        };
                        self.value.drain(prev..pos);
                        self.cursor_byte = prev;
                        self.scroll_cursor_into_view.set(true);
                        cx.emit(TextInputEvent::Changed(self.value.clone()));
                        cx.notify();
                    }
                }
                cx.stop_propagation();
            }
            "delete" => {
                if self.delete_selection_raw() {
                    self.scroll_cursor_into_view.set(true);
                    cx.emit(TextInputEvent::Changed(self.value.clone()));
                    cx.notify();
                } else {
                    let pos = self.clamp_cursor();
                    if pos < self.value.len() {
                        let next = if alt {
                            self.next_word_boundary(pos)
                        } else {
                            self.next_char_boundary(pos)
                        };
                        self.value.drain(pos..next);
                        self.scroll_cursor_into_view.set(true);
                        cx.emit(TextInputEvent::Changed(self.value.clone()));
                        cx.notify();
                    }
                }
                cx.stop_propagation();
            }
            "left" => {
                if !shift && let Some(range) = self.selected_range() {
                    self.move_cursor(range.start, false);
                } else {
                    let pos = self.clamp_cursor();
                    let next = if alt {
                        self.prev_word_boundary(pos)
                    } else {
                        self.prev_char_boundary(pos)
                    };
                    self.move_cursor(next, shift);
                }
                cx.notify();
                cx.stop_propagation();
            }
            "right" => {
                if !shift && let Some(range) = self.selected_range() {
                    self.move_cursor(range.end, false);
                } else {
                    let pos = self.clamp_cursor();
                    let next = if alt {
                        self.next_word_boundary(pos)
                    } else {
                        self.next_char_boundary(pos)
                    };
                    self.move_cursor(next, shift);
                }
                cx.notify();
                cx.stop_propagation();
            }
            "up" => {
                self.move_vertical(-1, shift);
                cx.notify();
                cx.stop_propagation();
            }
            "down" => {
                self.move_vertical(1, shift);
                cx.notify();
                cx.stop_propagation();
            }
            "home" => {
                let target = self.line_start_at(self.clamp_cursor());
                self.move_cursor(target, shift);
                cx.notify();
                cx.stop_propagation();
            }
            "end" => {
                let target = self.line_end_at(self.clamp_cursor());
                self.move_cursor(target, shift);
                cx.notify();
                cx.stop_propagation();
            }
            "enter" => {
                if self.multiline {
                    self.insert_text("\n", cx);
                } else {
                    cx.emit(TextInputEvent::Submitted);
                }
                cx.stop_propagation();
            }
            // Let Tab / Shift+Tab bubble to enclosing modal forms for focus traversal.
            "tab" => {}
            _ => {
                if let Some(key_char) = &ks.key_char
                    && !key_char.is_empty()
                    && !key_char.chars().all(|c| c.is_control())
                {
                    self.insert_text(key_char, cx);
                    cx.stop_propagation();
                }
            }
        }
    }

    pub fn render_with_theme(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_focused = self.focus_handle.is_focused(window);
        if is_focused && self.scroll_cursor_into_view.replace(false) {
            self.ensure_cursor_visible(window);
        }

        let border = if is_focused {
            theme.accent_green_border
        } else {
            theme.border_subtle
        };

        let cursor_pos = self.clamp_cursor();
        let selection = self.selected_range();
        let bounds_cell = Rc::clone(&self.last_bounds);
        let sx = self.scroll_x.get();
        let sy = self.scroll_y.get();

        let mut container = div()
            .relative()
            .track_focus(&self.focus_handle)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
            .on_key_down(cx.listener(Self::on_key_down))
            .w_full()
            .min_w(px(0.0))
            .px(px(TEXT_PAD_X))
            .py(px(TEXT_PAD_Y))
            .rounded(px(6.0))
            .bg(theme.bg_input)
            .border_1()
            .border_color(border)
            .text_sm()
            .line_height(px(LINE_HEIGHT_PX))
            .cursor_text()
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(Some(bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );

        if self.multiline {
            container = container
                .flex()
                .flex_col()
                .min_h(px(62.0))
                .max_h(px(130.0))
                .items_start();
        } else {
            container = container.min_h(px(34.0)).flex().items_center();
        }

        if self.monospace {
            container = container.font_family("Menlo");
        }

        if self.value.is_empty() {
            return container.child(
                div()
                    .flex()
                    .items_center()
                    .text_color(theme.text_muted)
                    .when(is_focused, |el| {
                        el.child(render_pulsing_caret(self.id, true, theme))
                    })
                    .child(self.placeholder.clone()),
            );
        }

        if self.multiline {
            let lines = line_ranges(&self.value);
            let mut col = div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .ml(px(-sx))
                .mt(px(-sy));
            for range in lines {
                col = col.child(render_text_line(
                    self.id,
                    &self.value,
                    range,
                    cursor_pos,
                    selection.clone(),
                    is_focused,
                    theme,
                ));
            }
            container.child(div().w_full().overflow_hidden().child(col))
        } else {
            container.child(
                div().flex_1().min_w(px(0.0)).overflow_hidden().child(
                    render_text_line(
                        self.id,
                        &self.value,
                        0..self.value.len(),
                        cursor_pos,
                        selection,
                        is_focused,
                        theme,
                    )
                    .ml(px(-sx)),
                ),
            )
        }
    }
}

fn render_pulsing_caret(input_id: usize, gap_right: bool, theme: Theme) -> impl IntoElement {
    div()
        .w(px(1.5))
        .h(px(15.0))
        .flex_shrink_0()
        .when(gap_right, |el| el.mr(px(1.0)))
        .bg(theme.accent_green)
        .with_animation(
            SharedString::from(format!("text-input-caret-pulse-{input_id}")),
            Animation::new(Duration::from_millis(1050))
                .repeat()
                .with_easing(pulsating_between(0.15, 1.0)),
            |el, opacity| el.opacity(opacity),
        )
}

fn render_text_line(
    input_id: usize,
    full_text: &str,
    line_range: Range<usize>,
    cursor_pos: usize,
    selection: Option<Range<usize>>,
    is_focused: bool,
    theme: Theme,
) -> gpui::Div {
    let mut row = div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .min_h(px(LINE_HEIGHT_PX))
        .text_color(theme.text_primary)
        .whitespace_nowrap();

    if let Some(sel) = selection {
        let sel_start = sel.start.max(line_range.start).min(line_range.end);
        let sel_end = sel.end.max(line_range.start).min(line_range.end);
        if sel_start < sel_end {
            let before = &full_text[line_range.start..sel_start];
            let selected = &full_text[sel_start..sel_end];
            let after = &full_text[sel_end..line_range.end];
            if !before.is_empty() {
                row = row.child(before.to_string());
            }
            row = row.child(
                div()
                    .rounded(px(2.0))
                    .bg(theme.accent_green_bg)
                    .text_color(theme.text_primary)
                    .child(selected.to_string()),
            );
            if !after.is_empty() {
                row = row.child(after.to_string());
            }
            return row;
        }
    }

    if is_focused && cursor_pos >= line_range.start && cursor_pos <= line_range.end {
        let before = &full_text[line_range.start..cursor_pos];
        let after = &full_text[cursor_pos..line_range.end];
        if !before.is_empty() {
            row = row.child(before.to_string());
        }
        row = row.child(render_pulsing_caret(input_id, false, theme));
        if !after.is_empty() {
            row = row.child(after.to_string());
        }
    } else {
        row = row.child(full_text[line_range].to_string());
    }

    row
}

fn is_word_sep(ch: char) -> bool {
    matches!(
        ch,
        '/' | ':' | '@' | '.' | '-' | '_' | '=' | ',' | ';' | '(' | ')' | '[' | ']'
    )
}

fn line_ranges(s: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in s.char_indices() {
        if ch == '\n' {
            ranges.push(start..idx);
            start = idx + 1;
        }
    }
    ranges.push(start..s.len());
    ranges
}

/// Computes the next focusable control index for `Tab` (`reverse = false`) or
/// `Shift+Tab` (`reverse = true`) traversal with wrap-around.
pub fn next_tab_index(current: Option<usize>, len: usize, reverse: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match current {
        None => Some(if reverse { len - 1 } else { 0 }),
        Some(idx) if idx >= len => Some(if reverse { len - 1 } else { 0 }),
        Some(idx) if reverse => Some(if idx == 0 { len - 1 } else { idx - 1 }),
        Some(idx) => Some((idx + 1) % len),
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_with_theme(Theme::dark(), window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_ranges_splits_single_and_multiline_text() {
        assert_eq!(line_ranges("hello"), vec![0..5]);
        assert_eq!(line_ranges("a\nbc\n"), vec![0..1, 2..4, 5..5]);
        assert_eq!(line_ranges(""), vec![0..0]);
    }

    #[test]
    fn next_tab_index_wraps_forward_backward_and_unfocused() {
        assert_eq!(next_tab_index(None, 0, false), None);
        assert_eq!(next_tab_index(Some(0), 0, true), None);

        // Unfocused initial entry
        assert_eq!(next_tab_index(None, 4, false), Some(0));
        assert_eq!(next_tab_index(None, 4, true), Some(3));

        // Forward wrap-around
        assert_eq!(next_tab_index(Some(0), 4, false), Some(1));
        assert_eq!(next_tab_index(Some(3), 4, false), Some(0));

        // Reverse wrap-around
        assert_eq!(next_tab_index(Some(2), 4, true), Some(1));
        assert_eq!(next_tab_index(Some(0), 4, true), Some(3));

        // Out-of-bounds current index
        assert_eq!(next_tab_index(Some(10), 3, false), Some(0));
        assert_eq!(next_tab_index(Some(10), 3, true), Some(2));
    }
}
