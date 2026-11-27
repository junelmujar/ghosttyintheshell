use crate::theme::Theme;
use gpui::{
    ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    MouseDownEvent, SharedString, Window, div, prelude::*, px,
};

#[derive(Debug, Clone)]
pub enum TextInputEvent {
    Changed(String),
    Submitted,
    Pasted(String),
}

/// Lightweight, single- or multi-line GPUI text input with keyboard editing,
/// clipboard copy/paste, and paste interception (for `user@host:port` parsing).
pub struct TextInput {
    focus_handle: FocusHandle,
    value: String,
    cursor_byte: usize,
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
            focus_handle: cx.focus_handle(),
            value: String::new(),
            cursor_byte: 0,
            placeholder: placeholder.into(),
            multiline: false,
            monospace: false,
            intercept_paste: false,
        }
    }

    pub fn with_value(mut self, value: impl Into<String>) -> Self {
        self.value = value.into();
        self.cursor_byte = self.value.len();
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
        cx.notify();
    }

    fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let filtered: String = if self.multiline {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text.chars().filter(|&c| c != '\n' && c != '\r').collect()
        };
        if filtered.is_empty() {
            return;
        }
        let pos = self.clamp_cursor();
        self.value.insert_str(pos, &filtered);
        self.cursor_byte = pos + filtered.len();
        cx.emit(TextInputEvent::Changed(self.value.clone()));
        cx.notify();
    }

    fn clamp_cursor(&self) -> usize {
        let mut idx = self.cursor_byte.min(self.value.len());
        while idx > 0 && !self.value.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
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

    fn on_mouse_down(
        &mut self,
        _event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        self.cursor_byte = self.value.len();
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let cmd = ks.modifiers.platform || ks.modifiers.control;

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
                    cx.write_to_clipboard(ClipboardItem::new_string(self.value.clone()));
                    cx.stop_propagation();
                    return;
                }
                "x" => {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.value.clone()));
                    self.value.clear();
                    self.cursor_byte = 0;
                    cx.emit(TextInputEvent::Changed(String::new()));
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "a" => {
                    self.cursor_byte = self.value.len();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    self.value.clear();
                    self.cursor_byte = 0;
                    cx.emit(TextInputEvent::Changed(String::new()));
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            }
        }

        match ks.key.as_str() {
            "backspace" => {
                let pos = self.clamp_cursor();
                if pos > 0 {
                    let prev = self.prev_char_boundary(pos);
                    self.value.drain(prev..pos);
                    self.cursor_byte = prev;
                    cx.emit(TextInputEvent::Changed(self.value.clone()));
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "delete" => {
                let pos = self.clamp_cursor();
                if pos < self.value.len() {
                    let next = self.next_char_boundary(pos);
                    self.value.drain(pos..next);
                    cx.emit(TextInputEvent::Changed(self.value.clone()));
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "left" => {
                let pos = self.clamp_cursor();
                self.cursor_byte = self.prev_char_boundary(pos);
                cx.notify();
                cx.stop_propagation();
            }
            "right" => {
                let pos = self.clamp_cursor();
                self.cursor_byte = self.next_char_boundary(pos);
                cx.notify();
                cx.stop_propagation();
            }
            "home" => {
                self.cursor_byte = 0;
                cx.notify();
                cx.stop_propagation();
            }
            "end" => {
                self.cursor_byte = self.value.len();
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
        let border = if is_focused {
            theme.accent_green_border
        } else {
            theme.border_subtle
        };

        let display_text = if self.value.is_empty() {
            None
        } else {
            Some(self.value.clone())
        };

        let cursor_pos = self.clamp_cursor();
        let (before_cursor, after_cursor) = self.value.split_at(cursor_pos);

        let mut container = div()
            .track_focus(&self.focus_handle)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_key_down(cx.listener(Self::on_key_down))
            .w_full()
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(6.0))
            .bg(theme.bg_input)
            .border_1()
            .border_color(border)
            .text_sm()
            .cursor_text()
            .overflow_hidden();

        if self.multiline {
            container = container.min_h(px(62.0)).items_start();
        } else {
            container = container.min_h(px(34.0)).flex().items_center();
        }

        if self.monospace {
            container = container.font_family("Menlo");
        }

        match display_text {
            None => container.child(
                div()
                    .flex()
                    .items_center()
                    .text_color(theme.text_muted)
                    .when(is_focused, |el| {
                        el.child(
                            div()
                                .w(px(1.5))
                                .h(px(15.0))
                                .mr(px(1.0))
                                .bg(theme.accent_green),
                        )
                    })
                    .child(self.placeholder.clone()),
            ),
            Some(_) if self.multiline => {
                let text = if is_focused {
                    format!("{before_cursor}▏{after_cursor}")
                } else {
                    self.value.clone()
                };
                container.child(
                    div()
                        .w_full()
                        .text_color(theme.text_primary)
                        .whitespace_nowrap()
                        .child(text),
                )
            }
            Some(_) => container.child(
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .text_color(theme.text_primary)
                    .whitespace_nowrap()
                    .child(before_cursor.to_string())
                    .when(is_focused, |el| {
                        el.child(div().w(px(1.5)).h(px(15.0)).bg(theme.accent_green))
                    })
                    .child(after_cursor.to_string()),
            ),
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_with_theme(Theme::dark(), window, cx)
    }
}
