use crate::model::{Entry, EntryId};
use crate::theme::Theme;
use crate::ui::header::{EntryRuntimeStatus, entry_icon_glyph};
use crate::ui::text_input::TextInput;
use gpui::{
    AnyElement, Entity, FontWeight, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle,
    SharedString, Window, div, point, prelude::*, px,
};
use std::collections::HashMap;
use std::rc::Rc;

pub struct SidebarProps<'a> {
    pub entries: &'a [Entry],
    pub filter_query: &'a str,
    pub selected_id: Option<&'a str>,
    pub hovered_id: Option<&'a str>,
    pub statuses: &'a HashMap<EntryId, EntryRuntimeStatus>,
    pub connected_counts: &'a HashMap<EntryId, (usize, usize)>,
    pub running_count: usize,
    pub is_drawer: bool,
    pub is_dragging_scrollbar: bool,
}

pub type SidebarEntryAction = Rc<dyn Fn(EntryId, &mut Window, &mut gpui::App)>;
pub type SidebarHoverAction = Rc<dyn Fn(Option<EntryId>, &mut Window, &mut gpui::App)>;
pub type SidebarContextAction = Rc<dyn Fn(EntryId, Point<Pixels>, &mut Window, &mut gpui::App)>;
pub type SidebarAction = Rc<dyn Fn(&mut Window, &mut gpui::App)>;
pub type SidebarThumbDragStart = Rc<dyn Fn(f32, f32, f32, f32, &mut Window, &mut gpui::App)>;

pub struct SidebarCallbacks {
    pub on_select: SidebarEntryAction,
    pub on_hover: SidebarHoverAction,
    pub on_toggle_run: SidebarEntryAction,
    pub on_context_menu: SidebarContextAction,
    pub on_stop_all: SidebarAction,
    pub on_new_entry: SidebarAction,
    pub on_thumb_drag_start: SidebarThumbDragStart,
}

pub fn render_sidebar(
    props: SidebarProps<'_>,
    filter_input: &Entity<TextInput>,
    scroll_handle: &ScrollHandle,
    theme: Theme,
    window: &Window,
    cx: &mut gpui::App,
    cb: SidebarCallbacks,
) -> AnyElement {
    let commands: Vec<&Entry> = props
        .entries
        .iter()
        .filter(|e| e.is_command() && e.matches_filter(props.filter_query))
        .collect();
    let ssh_entries: Vec<&Entry> = props
        .entries
        .iter()
        .filter(|e| e.is_ssh() && e.matches_filter(props.filter_query))
        .collect();
    let aws_entries: Vec<&Entry> = props
        .entries
        .iter()
        .filter(|e| e.is_aws_session() && e.matches_filter(props.filter_query))
        .collect();

    let total_commands = props.entries.iter().filter(|e| e.is_command()).count();
    let total_ssh = props.entries.iter().filter(|e| e.is_ssh()).count();
    let total_aws = props.entries.iter().filter(|e| e.is_aws_session()).count();

    let filter_el = filter_input.update(cx, |input, cx| {
        input
            .render_with_theme(theme, window, cx)
            .into_any_element()
    });

    let max_offset = f32::from(scroll_handle.max_offset().height);
    let viewport_h = f32::from(scroll_handle.bounds().size.height);
    let show_scrollbar = max_offset > 0.5 && viewport_h > 0.0;

    let list_id = if props.is_drawer {
        "sidebar-entry-list-drawer"
    } else {
        "sidebar-entry-list"
    };
    let mut list = div()
        .id(list_id)
        .track_scroll(scroll_handle)
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .overflow_y_scroll()
        .pl(px(10.0))
        .pr(if show_scrollbar { px(16.0) } else { px(10.0) })
        .pb(px(12.0))
        .gap(px(14.0));

    list = list.child(render_section(
        "COMMANDS",
        total_commands,
        &commands,
        &props,
        theme,
        &cb,
    ));
    list = list.child(render_section(
        "SSH CONNECTIONS",
        total_ssh,
        &ssh_entries,
        &props,
        theme,
        &cb,
    ));
    list = list.child(render_section(
        "AWS SESSIONS",
        total_aws,
        &aws_entries,
        &props,
        theme,
        &cb,
    ));

    let on_stop_all = cb.on_stop_all;
    let on_new_entry = cb.on_new_entry;
    let on_thumb_drag_start = cb.on_thumb_drag_start;

    let footer = div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(12.0))
        .border_t_1()
        .border_color(theme.border_subtle)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_color(theme.text_secondary)
                        .child(div().w(px(7.0)).h(px(7.0)).rounded(px(999.0)).bg(
                            if props.running_count > 0 {
                                theme.accent_green
                            } else {
                                theme.status_stopped
                            },
                        ))
                        .child(format!("{} running", props.running_count)),
                )
                .when(props.running_count > 0, |el| {
                    el.child(
                        div()
                            .id("sidebar-stop-all-btn")
                            .text_color(theme.danger_red)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.8))
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                on_stop_all(window, cx);
                            })
                            .child("Stop all"),
                    )
                }),
        )
        .child(
            div()
                .id("sidebar-new-entry-btn")
                .flex()
                .items_center()
                .justify_center()
                .w_full()
                .py(px(8.0))
                .rounded(px(6.0))
                .bg(theme.bg_surface)
                .border_1()
                .border_color(theme.border_subtle)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_primary)
                .cursor_pointer()
                .hover(|s| s.bg(theme.bg_surface_hover))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    on_new_entry(window, cx);
                })
                .child("+ New entry"),
        );

    div()
        .flex()
        .flex_col()
        .w(if props.is_drawer {
            px(276.0)
        } else {
            px(244.0)
        })
        .h_full()
        .flex_shrink_0()
        .bg(theme.bg_sidebar)
        .border_r_1()
        .border_color(theme.border_subtle)
        .child(
            div()
                .px(px(10.0))
                .pt(px(12.0))
                .pb(px(12.0))
                .child(filter_el),
        )
        .child(
            div()
                .relative()
                .flex()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .overflow_hidden()
                .child(list)
                .when(show_scrollbar, |el| {
                    let current_y = (-f32::from(scroll_handle.offset().y)).clamp(0.0, max_offset);
                    let total_h = (viewport_h + max_offset).max(1.0);
                    let thumb_frac = (viewport_h / total_h).clamp(0.10, 1.0);
                    let remaining_frac = (1.0 - thumb_frac).max(0.0);
                    let top_frac = (current_y / max_offset) * remaining_frac;
                    let bottom_frac = (remaining_frac - top_frac).max(0.0);
                    let page_px = (viewport_h * 0.85).max(40.0);
                    let track_h = (viewport_h - 8.0).max(1.0);
                    let travel_px = (track_h * remaining_frac).max(1.0);
                    let sh_up = scroll_handle.clone();
                    let sh_down = scroll_handle.clone();
                    let sb_prefix = if props.is_drawer {
                        "drawer-sb"
                    } else {
                        "sidebar-sb"
                    };
                    let is_dragging_sb = props.is_dragging_scrollbar;

                    el.child(
                        div()
                            .id(SharedString::from(format!("{sb_prefix}-track")))
                            .absolute()
                            .top(px(2.0))
                            .bottom(px(6.0))
                            .right(px(3.0))
                            .w(px(7.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .rounded(px(999.0))
                            .bg(theme.bg_pane_header)
                            .child(
                                div()
                                    .id(SharedString::from(format!("{sb_prefix}-up")))
                                    .w_full()
                                    .h(gpui::relative(top_frac))
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                        let next_y = (current_y - page_px).max(0.0);
                                        sh_up.set_offset(point(px(0.0), px(-next_y)));
                                        window.refresh();
                                    }),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{sb_prefix}-thumb")))
                                    .w(px(5.0))
                                    .h(gpui::relative(thumb_frac))
                                    .rounded(px(999.0))
                                    .cursor_pointer()
                                    .bg(if is_dragging_sb {
                                        theme.text_primary
                                    } else {
                                        theme.text_muted
                                    })
                                    .hover(|s| s.bg(theme.text_primary))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        move |event: &MouseDownEvent, window, cx| {
                                            cx.stop_propagation();
                                            on_thumb_drag_start(
                                                f32::from(event.position.y),
                                                current_y,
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
                                    .id(SharedString::from(format!("{sb_prefix}-down")))
                                    .w_full()
                                    .h(gpui::relative(bottom_frac))
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                        let next_y = (current_y + page_px).min(max_offset);
                                        sh_down.set_offset(point(px(0.0), px(-next_y)));
                                        window.refresh();
                                    }),
                            ),
                    )
                }),
        )
        .child(footer)
        .into_any_element()
}

fn render_section(
    title: &'static str,
    total_count: usize,
    entries: &[&Entry],
    props: &SidebarProps<'_>,
    theme: Theme,
    cb: &SidebarCallbacks,
) -> AnyElement {
    let mut section = div().flex().flex_col().gap(px(4.0)).child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(6.0))
            .pb(px(2.0))
            .text_xs()
            .text_color(theme.text_muted)
            .child(title)
            .child(total_count.to_string()),
    );

    if entries.is_empty() {
        section = section.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_xs()
                .text_color(theme.text_muted)
                .child("No matching entries"),
        );
    } else {
        for entry in entries {
            section = section.child(render_entry_row(entry, props, theme, cb));
        }
    }

    section.into_any_element()
}

fn render_entry_row(
    entry: &Entry,
    props: &SidebarProps<'_>,
    theme: Theme,
    cb: &SidebarCallbacks,
) -> AnyElement {
    let id = entry.id.clone();
    let is_selected = props.selected_id == Some(entry.id.as_str());
    let is_hovered = props.hovered_id == Some(entry.id.as_str());
    let status = props
        .statuses
        .get(&entry.id)
        .copied()
        .unwrap_or(EntryRuntimeStatus::Stopped);

    let subtitle = match (&entry.kind, status) {
        (crate::model::EntryKind::Ssh(ssh), s)
            if ssh.hosts.len() > 1 && s != EntryRuntimeStatus::Stopped =>
        {
            let (connected, total) = props
                .connected_counts
                .get(&entry.id)
                .copied()
                .unwrap_or((0, ssh.hosts.len()));
            format!("{connected}/{total} connected")
        }
        (crate::model::EntryKind::AwsSession(aws), s)
            if entry.is_multi_pane() && s != EntryRuntimeStatus::Stopped =>
        {
            let (active, total) = props
                .connected_counts
                .get(&entry.id)
                .copied()
                .unwrap_or((0, aws.commands.len()));
            format!("{active}/{total} active")
        }
        _ => entry.sidebar_subtitle(),
    };

    let dot_color = match status {
        EntryRuntimeStatus::Running => theme.accent_green,
        EntryRuntimeStatus::Connecting | EntryRuntimeStatus::Disconnected => theme.status_amber,
        EntryRuntimeStatus::Stopped => theme.status_stopped,
    };

    let on_select = cb.on_select.clone();
    let on_hover = cb.on_hover.clone();
    let on_toggle_run_dbl = cb.on_toggle_run.clone();
    let on_toggle_run_btn = cb.on_toggle_run.clone();
    let on_context_menu = cb.on_context_menu.clone();

    let id_hover = id.clone();
    let id_click = id.clone();
    let id_right = id.clone();
    let id_btn = id.clone();

    let is_active = status != EntryRuntimeStatus::Stopped;

    div()
        .id(SharedString::from(format!("sidebar-entry-{}", entry.id)))
        .flex()
        .items_center()
        .gap(px(9.0))
        .w_full()
        .px(px(8.0))
        .py(px(7.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .when(is_selected, |el| el.bg(theme.bg_surface_active))
        .when(!is_selected && is_hovered, |el| {
            el.bg(theme.bg_surface_hover)
        })
        .on_hover(move |hovered, window, cx| {
            if *hovered {
                on_hover(Some(id_hover.clone()), window, cx);
            } else {
                on_hover(None, window, cx);
            }
        })
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            on_select(id_click.clone(), window, cx);
            if event.click_count >= 2 {
                on_toggle_run_dbl(id_click.clone(), window, cx);
            }
        })
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            on_context_menu(id_right.clone(), event.position, window, cx);
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(26.0))
                .h(px(26.0))
                .flex_shrink_0()
                .rounded(px(6.0))
                .bg(theme.bg_surface)
                .border_1()
                .border_color(theme.border_subtle)
                .text_xs()
                .font_family("Menlo")
                .text_color(if is_active {
                    theme.accent_green
                } else {
                    theme.text_muted
                })
                .child(entry_icon_glyph(entry)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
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
                        .child(subtitle),
                ),
        )
        .child(if is_hovered {
            div()
                .id(SharedString::from(format!(
                    "sidebar-quick-run-{}",
                    entry.id
                )))
                .flex()
                .items_center()
                .justify_center()
                .w(px(22.0))
                .h(px(22.0))
                .rounded(px(5.0))
                .bg(theme.bg_surface)
                .border_1()
                .border_color(theme.border_strong)
                .text_xs()
                .text_color(if is_active {
                    theme.danger_red
                } else {
                    theme.accent_green
                })
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    on_toggle_run_btn(id_btn.clone(), window, cx);
                })
                .child(if is_active { "■" } else { "▶" })
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(16.0))
                .h(px(16.0))
                .flex_shrink_0()
                .child(div().w(px(7.0)).h(px(7.0)).rounded(px(999.0)).bg(dot_color))
                .into_any_element()
        })
        .into_any_element()
}
