use crate::model::{Entry, MultiHostLayout};
use crate::theme::Theme;
use gpui::{AnyElement, FontWeight, MouseButton, div, prelude::*, px};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryRuntimeStatus {
    Stopped,
    Connecting,
    Running,
    Disconnected,
}

pub struct HeaderProps<'a> {
    pub entry: Option<&'a Entry>,
    pub status: EntryRuntimeStatus,
    pub uptime: Option<String>,
    pub layout: MultiHostLayout,
    pub broadcast_enabled: bool,
    pub narrow: bool,
    pub is_dark: bool,
}

pub type HeaderAction = Box<dyn Fn(&mut gpui::Window, &mut gpui::App)>;
pub type HeaderLayoutAction = Box<dyn Fn(MultiHostLayout, &mut gpui::Window, &mut gpui::App)>;

pub struct HeaderCallbacks {
    pub on_toggle_sidebar: HeaderAction,
    pub on_set_layout: HeaderLayoutAction,
    pub on_toggle_broadcast: HeaderAction,
    pub on_restart: HeaderAction,
    pub on_duplicate: HeaderAction,
    pub on_edit: HeaderAction,
    pub on_start_stop: HeaderAction,
    pub on_toggle_theme: HeaderAction,
}

pub fn render_header(props: HeaderProps<'_>, theme: Theme, cb: HeaderCallbacks) -> AnyElement {
    let on_toggle_sidebar = cb.on_toggle_sidebar;
    let on_set_layout = std::rc::Rc::new(cb.on_set_layout);
    let on_toggle_broadcast = cb.on_toggle_broadcast;
    let on_restart = cb.on_restart;
    let on_duplicate = cb.on_duplicate;
    let on_edit = cb.on_edit;
    let on_start_stop = cb.on_start_stop;
    let on_toggle_theme = cb.on_toggle_theme;

    let left_group = div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .min_w(px(0.0))
        .child(
            div()
                .id("header-sidebar-toggle")
                .flex()
                .items_center()
                .justify_center()
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(6.0))
                .text_color(theme.text_secondary)
                .cursor_pointer()
                .hover(|s| s.bg(theme.bg_surface_hover).text_color(theme.text_primary))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    on_toggle_sidebar(window, cx);
                })
                .child("◧"),
        )
        .when_some(props.entry, |el, entry| {
            let icon = entry_icon_glyph(entry);
            el.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(6.0))
                    .bg(theme.bg_surface)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .text_xs()
                    .font_family("Menlo")
                    .text_color(theme.text_secondary)
                    .child(icon),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w(px(0.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(entry.name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family("Menlo")
                            .text_color(theme.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(entry.header_subtitle()),
                    ),
            )
        });

    let mut right_group = div().flex().items_center().flex_wrap().gap(px(8.0));

    if let Some(entry) = props.entry {
        let uptime_str = props.uptime.as_deref().unwrap_or("00:00:00");
        // Status pill
        let (pill_bg, pill_dot, pill_text_color, pill_label) = match props.status {
            EntryRuntimeStatus::Running => (
                theme.accent_green_bg,
                Some(theme.accent_green),
                theme.accent_green,
                format!("Running · {uptime_str}"),
            ),
            EntryRuntimeStatus::Connecting => (
                theme.status_amber_bg,
                Some(theme.status_amber),
                theme.status_amber,
                format!("Connecting · {uptime_str}"),
            ),
            EntryRuntimeStatus::Disconnected => (
                theme.status_amber_bg,
                Some(theme.status_amber),
                theme.status_amber,
                format!("Disconnected · {uptime_str}"),
            ),
            EntryRuntimeStatus::Stopped => (
                theme.bg_surface,
                None,
                theme.text_secondary,
                format_stopped_pill(entry.last_run_epoch_secs),
            ),
        };

        right_group = right_group.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(999.0))
                .bg(pill_bg)
                .text_xs()
                .text_color(pill_text_color)
                .when_some(pill_dot, |el, dot| {
                    el.child(div().w(px(6.0)).h(px(6.0)).rounded(px(999.0)).bg(dot))
                })
                .child(pill_label),
        );

        // Multi-pane Splits / Tabs switcher & Broadcast toggle (visible when running/connecting)
        if entry.is_multi_pane() && props.status != EntryRuntimeStatus::Stopped {
            let set_splits = on_set_layout.clone();
            let set_tabs = on_set_layout;
            right_group = right_group
                .child(
                    div()
                        .flex()
                        .items_center()
                        .p(px(2.0))
                        .rounded(px(7.0))
                        .bg(theme.bg_surface)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .child(
                            div()
                                .id("header-layout-splits")
                                .px(px(9.0))
                                .py(px(4.0))
                                .rounded(px(5.0))
                                .text_xs()
                                .cursor_pointer()
                                .when(props.layout == MultiHostLayout::Splits, |el| {
                                    el.bg(theme.bg_surface_active)
                                        .text_color(theme.text_primary)
                                        .font_weight(FontWeight::MEDIUM)
                                })
                                .when(props.layout != MultiHostLayout::Splits, |el| {
                                    el.text_color(theme.text_secondary)
                                })
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    set_splits(MultiHostLayout::Splits, window, cx);
                                })
                                .child("⊞ Splits"),
                        )
                        .child(
                            div()
                                .id("header-layout-tabs")
                                .px(px(9.0))
                                .py(px(4.0))
                                .rounded(px(5.0))
                                .text_xs()
                                .cursor_pointer()
                                .when(props.layout == MultiHostLayout::Tabs, |el| {
                                    el.bg(theme.bg_surface_active)
                                        .text_color(theme.text_primary)
                                        .font_weight(FontWeight::MEDIUM)
                                })
                                .when(props.layout != MultiHostLayout::Tabs, |el| {
                                    el.text_color(theme.text_secondary)
                                })
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    set_tabs(MultiHostLayout::Tabs, window, cx);
                                })
                                .child("❐ Tabs"),
                        ),
                )
                .child(
                    div()
                        .id("header-broadcast-toggle")
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(7.0))
                        .border_1()
                        .text_xs()
                        .cursor_pointer()
                        .when(props.broadcast_enabled, |el| {
                            el.bg(theme.accent_green_bg)
                                .border_color(theme.accent_green_border)
                                .text_color(theme.accent_green)
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .when(!props.broadcast_enabled, |el| {
                            el.bg(theme.bg_surface)
                                .border_color(theme.border_subtle)
                                .text_color(theme.text_secondary)
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            on_toggle_broadcast(window, cx);
                        })
                        .child("((•)) Broadcast"),
                );
        }

        // Restart icon button (when active)
        if props.status != EntryRuntimeStatus::Stopped {
            right_group = right_group.child(
                div()
                    .id("header-restart-btn")
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(6.0))
                    .text_color(theme.text_secondary)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.bg_surface_hover).text_color(theme.text_primary))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        on_restart(window, cx);
                    })
                    .child("↻"),
            );
        }

        // Duplicate icon button
        right_group = right_group.child(
            div()
                .id("header-duplicate-btn")
                .flex()
                .items_center()
                .justify_center()
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(6.0))
                .text_color(theme.text_secondary)
                .cursor_pointer()
                .hover(|s| s.bg(theme.bg_surface_hover).text_color(theme.text_primary))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    on_duplicate(window, cx);
                })
                .child("⧉"),
        );

        // Edit icon button
        right_group = right_group.child(
            div()
                .id("header-edit-btn")
                .flex()
                .items_center()
                .justify_center()
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(6.0))
                .text_color(theme.text_secondary)
                .cursor_pointer()
                .hover(|s| s.bg(theme.bg_surface_hover).text_color(theme.text_primary))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    on_edit(window, cx);
                })
                .child("✎"),
        );

        // Start / Stop primary button
        let is_active = props.status != EntryRuntimeStatus::Stopped;
        right_group = right_group.child(
            div()
                .id("header-start-stop-btn")
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(is_active, |el| {
                    el.bg(theme.danger_red_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .text_color(theme.danger_red)
                        .child("■  Stop")
                })
                .when(!is_active, |el| {
                    el.bg(theme.accent_green)
                        .text_color(theme.text_on_accent)
                        .child("▶  Start")
                })
                .hover(|s| s.opacity(0.9))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    on_start_stop(window, cx);
                }),
        );
    }

    // Theme switch button (Dark / Light)
    right_group = right_group.child(
        div()
            .id("header-theme-toggle")
            .flex()
            .items_center()
            .justify_center()
            .w(px(28.0))
            .h(px(28.0))
            .rounded(px(6.0))
            .text_xs()
            .text_color(theme.text_secondary)
            .cursor_pointer()
            .hover(|s| s.bg(theme.bg_surface_hover).text_color(theme.text_primary))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                on_toggle_theme(window, cx);
            })
            .child(if props.is_dark { "☀" } else { "☾" }),
    );

    div()
        .flex()
        .when(props.narrow, |el| el.flex_col().items_start().gap(px(8.0)))
        .when(!props.narrow, |el| {
            el.flex_row().items_center().justify_between()
        })
        .w_full()
        .min_h(px(50.0))
        .px(px(14.0))
        .py(px(8.0))
        .bg(theme.bg_header)
        .border_b_1()
        .border_color(theme.border_subtle)
        .child(left_group)
        .child(right_group)
        .into_any_element()
}

pub fn entry_icon_glyph(entry: &Entry) -> &'static str {
    if entry.is_command() {
        ">_"
    } else if entry.is_aws_session() {
        "☁"
    } else if entry.is_multi_host_ssh() {
        "▤"
    } else {
        "▭"
    }
}

fn format_stopped_pill(last_run_epoch_secs: Option<u64>) -> String {
    let Some(last) = last_run_epoch_secs else {
        return "Stopped".to_string();
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(last);
    let diff = now.saturating_sub(last);
    if diff < 60 {
        "Stopped · just now".to_string()
    } else if diff < 3_600 {
        format!("Stopped · last run {} m ago", diff / 60)
    } else if diff < 86_400 {
        format!("Stopped · last run {} h ago", diff / 3_600)
    } else {
        format!("Stopped · last run {} d ago", diff / 86_400)
    }
}
