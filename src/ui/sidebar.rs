use crate::model::{Entry, EntryId};
use crate::theme::Theme;
use crate::ui::header::{EntryRuntimeStatus, entry_icon_glyph};
use crate::ui::text_input::TextInput;
use gpui::{
    AnyElement, Entity, FontWeight, MouseButton, Pixels, Point, SharedString, Window, div,
    prelude::*, px,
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
}

pub type SidebarEntryAction = Rc<dyn Fn(EntryId, &mut Window, &mut gpui::App)>;
pub type SidebarHoverAction = Rc<dyn Fn(Option<EntryId>, &mut Window, &mut gpui::App)>;
pub type SidebarContextAction = Rc<dyn Fn(EntryId, Point<Pixels>, &mut Window, &mut gpui::App)>;
pub type SidebarAction = Rc<dyn Fn(&mut Window, &mut gpui::App)>;

pub struct SidebarCallbacks {
    pub on_select: SidebarEntryAction,
    pub on_hover: SidebarHoverAction,
    pub on_toggle_run: SidebarEntryAction,
    pub on_context_menu: SidebarContextAction,
    pub on_stop_all: SidebarAction,
    pub on_new_entry: SidebarAction,
}

pub fn render_sidebar(
    props: SidebarProps<'_>,
    filter_input: &Entity<TextInput>,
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

    let mut list = div()
        .flex()
        .flex_col()
        .flex_1()
        .overflow_hidden()
        .px(px(10.0))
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
        .child(list)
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
