use crate::model::MultiHostLayout;
use crate::session::{EntrySession, PaneId, PaneSession};
use crate::theme::Theme;
use crate::ui::header::EntryRuntimeStatus;
use crate::ui::terminal_view::{
    TerminalPaneCallbacks, TerminalSelection, TerminalSelectionStart, render_terminal_pane,
};
use gpui::{AnyElement, FontWeight, MouseButton, SharedString, Window, div, prelude::*, px};
use std::collections::HashMap;
use std::rc::Rc;

pub type PaneIdAction = Rc<dyn Fn(PaneId, &mut Window, &mut gpui::App)>;
pub type PaneIdInputAction = Rc<dyn Fn(PaneId, Vec<u8>, &mut Window, &mut gpui::App)>;
pub type PaneIdScrollAction = Rc<dyn Fn(PaneId, isize, &mut Window, &mut gpui::App)>;
pub type PaneIdThumbDragStart = Rc<dyn Fn(PaneId, f32, f32, f32, f32, &mut Window, &mut gpui::App)>;
pub type PaneIdSelectionStart =
    Rc<dyn Fn(PaneId, TerminalSelectionStart, &mut Window, &mut gpui::App)>;

pub struct MultiHostCallbacks {
    pub on_focus_pane: PaneIdAction,
    pub on_input_pane: PaneIdInputAction,
    pub on_scroll_pane: PaneIdScrollAction,
    pub on_thumb_drag_start: PaneIdThumbDragStart,
    pub on_selection_start: PaneIdSelectionStart,
    pub on_close_pane: PaneIdAction,
    pub on_reconnect_pane: PaneIdAction,
    pub on_toggle_maximize: PaneIdAction,
    pub on_toggle_broadcast_exclude: PaneIdAction,
}

pub struct MultiHostProps<'a> {
    pub entry_id: &'a str,
    pub session: &'a EntrySession,
    pub layout: MultiHostLayout,
    pub broadcast_enabled: bool,
    pub focused_pane_id: Option<PaneId>,
    pub maximized_pane_id: Option<PaneId>,
    pub dragging_scrollbar_pane_id: Option<PaneId>,
    pub selections: &'a HashMap<PaneId, TerminalSelection>,
    pub narrow: bool,
}

/// Formats the contextual broadcast status banner matching `ui/01`, `ui/04`, and `ui/08`.
pub fn format_broadcast_banner(connected: usize, included: usize, total: usize) -> String {
    if connected == 0 {
        "Broadcast is on. Typing will go to every host once it connects.".to_string()
    } else if included == total {
        format!("Typing goes to all {total} hosts. Click a host's Broadcast tag to leave it out.")
    } else {
        format!(
            "Typing goes to {included} of {total} hosts. Click a host's Broadcast tag to leave it out."
        )
    }
}

/// Renders either a single pane, an adaptive multi-host Splits grid (with optional
/// per-pane maximize matching `ui/01`, `03`, `04`, `15`, `18`), or a Tabs strip (`ui/02`),
/// topped by the contextual Broadcast banner whenever broadcast mode is enabled.
pub fn render_session_panes(
    props: MultiHostProps<'_>,
    theme: Theme,
    window: &Window,
    cb: MultiHostCallbacks,
) -> AnyElement {
    let panes = &props.session.panes;
    if panes.is_empty() {
        return div().flex_1().bg(theme.bg_terminal).into_any_element();
    }

    let active_pane_id = props
        .focused_pane_id
        .filter(|id| panes.iter().any(|p| p.id == *id))
        .unwrap_or(panes[0].id);

    // Single pane (Command or single-host SSH, or only 1 remaining host in a fleet)
    if panes.len() == 1 {
        let pane = &panes[0];
        let dragging_sb = props.dragging_scrollbar_pane_id == Some(pane.id);
        return render_one_pane(
            props.entry_id,
            pane,
            true,
            false,
            false,
            false,
            dragging_sb,
            props.selections.get(&pane.id).copied(),
            theme,
            window,
            &cb,
        );
    }

    let banner = if props.broadcast_enabled {
        let (connected, _) = props.session.connected_count();
        let (included, total) = props.session.broadcast_counts();
        let text = format_broadcast_banner(connected, included, total);
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .w_full()
                .min_h(px(30.0))
                .px(px(14.0))
                .py(px(6.0))
                .bg(theme.broadcast_banner_bg)
                .border_b_1()
                .border_color(theme.accent_green_border)
                .text_xs()
                .text_color(theme.broadcast_banner_text)
                .child("((•))")
                .child(text)
                .into_any_element(),
        )
    } else {
        None
    };

    let body = if props.layout == MultiHostLayout::Splits
        && let Some(max_id) = props.maximized_pane_id
        && let Some(pane) = panes.iter().find(|p| p.id == max_id)
    {
        render_one_pane(
            props.entry_id,
            pane,
            true,
            true,
            true,
            props.broadcast_enabled,
            props.dragging_scrollbar_pane_id == Some(pane.id),
            props.selections.get(&pane.id).copied(),
            theme,
            window,
            &cb,
        )
    } else {
        match props.layout {
            MultiHostLayout::Tabs => render_tabs_view(
                props.entry_id,
                panes,
                active_pane_id,
                props.broadcast_enabled,
                props.dragging_scrollbar_pane_id,
                props.selections,
                theme,
                window,
                &cb,
            ),
            MultiHostLayout::Splits => render_splits_grid(
                props.entry_id,
                panes,
                active_pane_id,
                props.broadcast_enabled,
                props.dragging_scrollbar_pane_id,
                props.selections,
                props.narrow,
                theme,
                window,
                &cb,
            ),
        }
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .size_full()
        .min_h(px(0.0))
        .children(banner)
        .child(body)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_tabs_view(
    entry_id: &str,
    panes: &[PaneSession],
    active_pane_id: PaneId,
    broadcast_enabled: bool,
    dragging_scrollbar_pane_id: Option<PaneId>,
    selections: &HashMap<PaneId, TerminalSelection>,
    theme: Theme,
    window: &Window,
    cb: &MultiHostCallbacks,
) -> AnyElement {
    let mut tab_bar = div()
        .flex()
        .items_center()
        .w_full()
        .h(px(34.0))
        .px(px(10.0))
        .gap(px(4.0))
        .bg(theme.bg_header)
        .border_b_1()
        .border_color(theme.border_subtle);

    for pane in panes {
        let is_active = pane.id == active_pane_id;
        let dot_color = match pane.status {
            EntryRuntimeStatus::Running => theme.accent_green,
            EntryRuntimeStatus::Connecting | EntryRuntimeStatus::Disconnected => theme.status_amber,
            EntryRuntimeStatus::Stopped => theme.status_stopped,
        };
        let on_focus = cb.on_focus_pane.clone();
        let pid = pane.id;

        tab_bar = tab_bar.child(
            div()
                .id(SharedString::from(format!("host-tab-{entry_id}-{pid}")))
                .flex()
                .items_center()
                .gap(px(6.0))
                .h_full()
                .px(px(10.0))
                .cursor_pointer()
                .border_b_2()
                .when(is_active, |el| {
                    el.border_color(theme.accent_green)
                        .text_color(theme.text_primary)
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!is_active, |el| {
                    el.border_color(theme.bg_header)
                        .text_color(theme.text_secondary)
                        .hover(|s| s.text_color(theme.text_primary))
                })
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    on_focus(pid, window, cx);
                })
                .child(div().w(px(6.0)).h(px(6.0)).rounded(px(999.0)).bg(dot_color))
                .child(
                    div()
                        .text_xs()
                        .font_family("Menlo")
                        .child(pane.label.clone()),
                ),
        );
    }

    let active_pane = panes
        .iter()
        .find(|p| p.id == active_pane_id)
        .unwrap_or(&panes[0]);

    let body = render_one_pane(
        entry_id,
        active_pane,
        true,
        false,
        false,
        broadcast_enabled,
        dragging_scrollbar_pane_id == Some(active_pane.id),
        selections.get(&active_pane.id).copied(),
        theme,
        window,
        cb,
    );

    div()
        .flex()
        .flex_col()
        .flex_1()
        .size_full()
        .min_h(px(0.0))
        .child(tab_bar)
        .child(body)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_splits_grid(
    entry_id: &str,
    panes: &[PaneSession],
    active_pane_id: PaneId,
    broadcast_enabled: bool,
    dragging_scrollbar_pane_id: Option<PaneId>,
    selections: &HashMap<PaneId, TerminalSelection>,
    narrow: bool,
    theme: Theme,
    window: &Window,
    cb: &MultiHostCallbacks,
) -> AnyElement {
    let cols = grid_columns(panes.len(), narrow);

    let mut grid = div()
        .flex()
        .flex_col()
        .flex_1()
        .size_full()
        .min_h(px(0.0))
        .bg(theme.bg_window);

    for row_chunk in panes.chunks(cols) {
        let mut row = div().flex().flex_row().flex_1().min_h(px(0.0)).w_full();
        for pane in row_chunk {
            let is_focused = pane.id == active_pane_id;
            let cell = render_one_pane(
                entry_id,
                pane,
                is_focused,
                true,
                false,
                broadcast_enabled,
                dragging_scrollbar_pane_id == Some(pane.id),
                selections.get(&pane.id).copied(),
                theme,
                window,
                cb,
            );
            row = row.child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(cell),
            );
        }
        grid = grid.child(row);
    }

    grid.into_any_element()
}

/// Computes the number of split columns for `pane_count` panes.
pub fn grid_columns(pane_count: usize, narrow: bool) -> usize {
    if narrow || pane_count <= 1 {
        1
    } else if pane_count <= 6 {
        2
    } else {
        3
    }
}

#[allow(clippy::too_many_arguments)]
fn render_one_pane(
    entry_id: &str,
    pane: &PaneSession,
    focused: bool,
    show_maximize: bool,
    is_maximized: bool,
    broadcast_active: bool,
    is_dragging_scrollbar: bool,
    selection: Option<TerminalSelection>,
    theme: Theme,
    window: &Window,
    cb: &MultiHostCallbacks,
) -> AnyElement {
    let pid = pane.id;
    let on_focus = cb.on_focus_pane.clone();
    let on_input = cb.on_input_pane.clone();
    let on_scroll = cb.on_scroll_pane.clone();
    let on_thumb_drag = cb.on_thumb_drag_start.clone();
    let on_sel_start = cb.on_selection_start.clone();
    let on_close = cb.on_close_pane.clone();
    let on_reconnect = cb.on_reconnect_pane.clone();
    let on_max = if show_maximize {
        let f = cb.on_toggle_maximize.clone();
        Some(Rc::new(move |window: &mut Window, cx: &mut gpui::App| {
            f(pid, window, cx);
        })
            as crate::ui::terminal_view::TerminalActionCallback)
    } else {
        None
    };
    let on_ex = if broadcast_active {
        let f = cb.on_toggle_broadcast_exclude.clone();
        Some(Rc::new(move |window: &mut Window, cx: &mut gpui::App| {
            f(pid, window, cx);
        })
            as crate::ui::terminal_view::TerminalActionCallback)
    } else {
        None
    };

    render_terminal_pane(
        &format!("pane-{entry_id}-{pid}"),
        pane,
        focused,
        is_maximized,
        broadcast_active,
        is_dragging_scrollbar,
        selection,
        theme,
        window,
        TerminalPaneCallbacks {
            on_focus: Rc::new(move |window, cx| on_focus(pid, window, cx)),
            on_input: Rc::new(move |bytes, window, cx| on_input(pid, bytes, window, cx)),
            on_scroll: Rc::new(move |delta, window, cx| on_scroll(pid, delta, window, cx)),
            on_thumb_drag_start: Rc::new(move |sy, so, mo, tp, window, cx| {
                on_thumb_drag(pid, sy, so, mo, tp, window, cx);
            }),
            on_selection_start: Rc::new(move |start, window, cx| {
                on_sel_start(pid, start, window, cx);
            }),
            on_close: Rc::new(move |window, cx| on_close(pid, window, cx)),
            on_reconnect: Rc::new(move |window, cx| on_reconnect(pid, window, cx)),
            on_toggle_maximize: on_max,
            on_toggle_broadcast_exclude: on_ex,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_columns_adapts_for_desktop_and_narrow() {
        assert_eq!(grid_columns(1, false), 1);
        assert_eq!(grid_columns(2, false), 2);
        assert_eq!(grid_columns(4, false), 2);
        assert_eq!(grid_columns(4, true), 1);
        assert_eq!(grid_columns(9, false), 3);
    }

    #[test]
    fn broadcast_banner_matches_connecting_all_and_partial_mockups() {
        assert_eq!(
            format_broadcast_banner(0, 4, 4),
            "Broadcast is on. Typing will go to every host once it connects."
        );
        assert_eq!(
            format_broadcast_banner(4, 4, 4),
            "Typing goes to all 4 hosts. Click a host's Broadcast tag to leave it out."
        );
        assert_eq!(
            format_broadcast_banner(4, 3, 4),
            "Typing goes to 3 of 4 hosts. Click a host's Broadcast tag to leave it out."
        );
    }
}
