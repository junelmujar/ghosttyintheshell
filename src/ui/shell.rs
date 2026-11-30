use crate::model::{
    Entry, EntryId, EntryKind, MultiHostLayout, ThemePreference, generate_entry_id,
};
use crate::session::{PaneId, SessionManager};
use crate::storage::{AppConfig, ConfigStore};
use crate::terminal::worker::{WorkerSignal, WorkerSignalReceiver};
use crate::theme::Theme;
use crate::ui::entry_modal::{EntryModal, EntryModalEvent};
use crate::ui::header::{EntryRuntimeStatus, HeaderCallbacks, HeaderProps, render_header};
use crate::ui::multi_host::{
    MultiHostCallbacks, MultiHostProps, grid_columns, render_session_panes,
};
use crate::ui::sidebar::{SidebarCallbacks, SidebarProps, render_sidebar};
use crate::ui::stopped_card::render_stopped_card;
use crate::ui::terminal_view::encode_key_event;
use crate::ui::text_input::{TextInput, TextInputEvent};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent, MouseButton,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, Subscription, Task, Window, div,
    point, prelude::*, px,
};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const NARROW_BREAKPOINT_PX: f32 = 760.0;
const DEFAULT_COLS: u16 = 100;
const DEFAULT_ROWS: u16 = 32;

struct ContextMenuState {
    entry_id: EntryId,
    position: Point<Pixels>,
}

#[derive(Debug, Clone)]
enum AppScrollbarDrag {
    Sidebar {
        start_y: f32,
        start_offset: f32,
        max_offset: f32,
        travel_px: f32,
    },
    Terminal {
        entry_id: EntryId,
        pane_id: PaneId,
        start_y: f32,
        start_offset: f32,
        last_sent_offset: i64,
        max_offset: f32,
        travel_px: f32,
    },
}

/// Top-level Shellbay GPUI application shell.
pub struct ShellbayApp {
    focus_handle: FocusHandle,
    store: Option<ConfigStore>,
    config: AppConfig,
    selected_id: Option<EntryId>,
    hovered_id: Option<EntryId>,
    filter_input: Entity<TextInput>,
    filter_query: String,
    sessions: SessionManager,
    focused_pane_ids: HashMap<EntryId, PaneId>,
    maximized_pane_ids: HashMap<EntryId, PaneId>,
    last_pane_sizes: HashMap<PaneId, (u16, u16)>,
    active_layouts: HashMap<EntryId, MultiHostLayout>,
    active_broadcast: HashMap<EntryId, bool>,
    sidebar_scroll: ScrollHandle,
    scrollbar_drag: Option<AppScrollbarDrag>,
    modal: Option<(Entity<EntryModal>, Subscription)>,
    confirming_quit: bool,
    context_menu: Option<ContextMenuState>,
    drawer_open: bool,
    uptime_task: Option<Task<()>>,
    _filter_sub: Subscription,
}

impl Focusable for ShellbayApp {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ShellbayApp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = ConfigStore::default_store().ok();
        let config = store
            .as_ref()
            .and_then(|s| s.load_or_default().ok())
            .unwrap_or_default();

        let selected_id = config.entries.first().map(|e| e.id.clone());

        let filter_input = cx.new(|cx| TextInput::new("Filter entries", cx));
        let filter_sub = cx.subscribe(&filter_input, |this, _, event, cx| {
            if let TextInputEvent::Changed(query) = event {
                this.filter_query = query.clone();
                cx.notify();
            }
        });

        Self {
            focus_handle: cx.focus_handle(),
            store,
            config,
            selected_id,
            hovered_id: None,
            filter_input,
            filter_query: String::new(),
            sessions: SessionManager::default(),
            focused_pane_ids: HashMap::new(),
            maximized_pane_ids: HashMap::new(),
            last_pane_sizes: HashMap::new(),
            active_layouts: HashMap::new(),
            active_broadcast: HashMap::new(),
            sidebar_scroll: ScrollHandle::new(),
            scrollbar_drag: None,
            modal: None,
            confirming_quit: false,
            context_menu: None,
            drawer_open: false,
            uptime_task: None,
            _filter_sub: filter_sub,
        }
    }

    fn persist(&self) {
        if let Some(store) = &self.store {
            let _ = store.save(&self.config);
        }
    }

    fn current_theme(&self, window: &Window) -> Theme {
        match self.config.preferences.theme {
            ThemePreference::Dark => Theme::dark(),
            ThemePreference::Light => Theme::light(),
            ThemePreference::System => match window.appearance() {
                gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight => {
                    Theme::light()
                }
                gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark => Theme::dark(),
            },
        }
    }

    fn selected_entry(&self) -> Option<&Entry> {
        let id = self.selected_id.as_deref()?;
        self.config.entries.iter().find(|e| e.id == id)
    }

    fn status_map(&self) -> HashMap<EntryId, EntryRuntimeStatus> {
        self.config
            .entries
            .iter()
            .map(|e| (e.id.clone(), self.sessions.status_for(&e.id)))
            .collect()
    }

    fn ensure_uptime_ticker(&mut self, cx: &mut Context<Self>) {
        if !self.sessions.has_active_sessions() {
            self.uptime_task = None;
            return;
        }
        if self.uptime_task.is_some() {
            return;
        }
        // Run 1 Hz clock strictly while at least one session is active.
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep_going = this
                    .update(cx, |app, cx| {
                        let active = app.sessions.has_active_sessions();
                        if !active {
                            app.uptime_task = None;
                        }
                        cx.notify();
                        active
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        });
        self.uptime_task = Some(task);
    }

    fn open_new_modal(&mut self, cx: &mut Context<Self>) {
        self.context_menu = None;
        let modal = cx.new(EntryModal::new_entry);
        let sub = cx.subscribe(&modal, Self::on_modal_event);
        self.modal = Some((modal, sub));
        cx.notify();
    }

    fn open_edit_modal(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(entry) = self
            .config
            .entries
            .iter()
            .find(|e| e.id == entry_id)
            .cloned()
        else {
            return;
        };
        let modal = cx.new(|cx| EntryModal::edit_entry(&entry, cx));
        let sub = cx.subscribe(&modal, Self::on_modal_event);
        self.modal = Some((modal, sub));
        cx.notify();
    }

    fn on_modal_event(
        &mut self,
        _modal: Entity<EntryModal>,
        event: &EntryModalEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            EntryModalEvent::Saved(saved) => {
                if let Some(existing) = self.config.entries.iter_mut().find(|e| e.id == saved.id) {
                    *existing = saved.clone();
                } else {
                    self.config.entries.push(saved.clone());
                }
                self.selected_id = Some(saved.id.clone());
                self.modal = None;
                self.persist();
                cx.notify();
            }
            EntryModalEvent::Deleted(id) => {
                self.delete_entry(id, cx);
                self.modal = None;
                cx.notify();
            }
            EntryModalEvent::Cancelled => {
                self.modal = None;
                cx.notify();
            }
        }
    }

    fn duplicate_entry(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(orig) = self
            .config
            .entries
            .iter()
            .find(|e| e.id == entry_id)
            .cloned()
        else {
            return;
        };
        let prefix = if orig.is_command() {
            "cmd"
        } else if orig.is_aws_session() {
            "aws"
        } else {
            "ssh"
        };
        let mut copy = orig;
        copy.id = generate_entry_id(prefix);
        copy.name = format!("{} copy", copy.name);
        copy.last_run_epoch_secs = None;
        let new_id = copy.id.clone();
        self.config.entries.push(copy);
        self.selected_id = Some(new_id);
        self.persist();
        cx.notify();
    }

    fn delete_entry(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.sessions.stop_entry(entry_id);
        self.config.entries.retain(|e| e.id != entry_id);
        self.focused_pane_ids.remove(entry_id);
        self.maximized_pane_ids.remove(entry_id);
        self.active_layouts.remove(entry_id);
        self.active_broadcast.remove(entry_id);
        if self.selected_id.as_deref() == Some(entry_id) {
            self.selected_id = self.config.entries.first().map(|e| e.id.clone());
        }
        self.ensure_uptime_ticker(cx);
        self.persist();
        cx.notify();
    }

    fn toggle_run(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        if self.sessions.status_for(entry_id) == EntryRuntimeStatus::Stopped {
            self.start_entry(entry_id, cx);
        } else {
            self.stop_entry(entry_id, cx);
        }
    }

    fn start_entry(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let Some(entry) = self
            .config
            .entries
            .iter_mut()
            .find(|e| e.id == entry_id)
            .map(|e| {
                e.last_run_epoch_secs = Some(now);
                e.clone()
            })
        else {
            return;
        };

        match &entry.kind {
            EntryKind::Ssh(ssh) => {
                self.active_layouts
                    .entry(entry.id.clone())
                    .or_insert(ssh.default_layout);
                self.active_broadcast
                    .entry(entry.id.clone())
                    .or_insert(ssh.broadcast_on_start);
            }
            EntryKind::AwsSession(aws) => {
                self.active_layouts
                    .entry(entry.id.clone())
                    .or_insert(aws.default_layout);
                self.active_broadcast
                    .entry(entry.id.clone())
                    .or_insert(aws.broadcast_on_start);
            }
            EntryKind::Command(_) => {}
        }

        let scrollback = self.config.preferences.scrollback_lines;
        let receivers = self
            .sessions
            .start_entry(&entry, DEFAULT_COLS, DEFAULT_ROWS, scrollback);

        if let Some((first_id, _)) = receivers.first() {
            self.focused_pane_ids.insert(entry.id.clone(), *first_id);
        }
        self.maximized_pane_ids.remove(&entry.id);

        for (pane_id, rx) in receivers {
            self.spawn_worker_listener(entry.id.clone(), pane_id, rx, cx);
        }

        self.ensure_uptime_ticker(cx);
        self.persist();
        cx.notify();
    }

    fn reconnect_pane(&mut self, entry_id: &str, pane_id: PaneId, cx: &mut Context<Self>) {
        let Some(entry) = self
            .config
            .entries
            .iter()
            .find(|e| e.id == entry_id)
            .cloned()
        else {
            return;
        };
        let scrollback = self.config.preferences.scrollback_lines;
        if let Some(rx) =
            self.sessions
                .reconnect_pane(&entry, pane_id, DEFAULT_COLS, DEFAULT_ROWS, scrollback)
        {
            self.spawn_worker_listener(entry.id, pane_id, rx, cx);
        }
        self.ensure_uptime_ticker(cx);
        cx.notify();
    }

    fn close_pane(&mut self, entry_id: &str, pane_id: PaneId, cx: &mut Context<Self>) {
        self.sessions.close_pane(entry_id, pane_id);
        self.last_pane_sizes.remove(&pane_id);

        if self.maximized_pane_ids.get(entry_id).copied() == Some(pane_id) {
            self.maximized_pane_ids.remove(entry_id);
        }
        if self.focused_pane_ids.get(entry_id).copied() == Some(pane_id) {
            if let Some(next_id) = self
                .sessions
                .get(entry_id)
                .and_then(|s| s.panes.first().map(|p| p.id))
            {
                self.focused_pane_ids.insert(entry_id.to_string(), next_id);
            } else {
                self.focused_pane_ids.remove(entry_id);
            }
        }

        self.ensure_uptime_ticker(cx);
        cx.notify();
    }

    fn spawn_worker_listener(
        &self,
        entry_id: EntryId,
        pane_id: PaneId,
        rx: WorkerSignalReceiver,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            loop {
                // True Waker-based async await: occupies 0 threads in GPUI's background executor.
                let Some(signal) = rx.recv().await else {
                    break;
                };

                let mut restart_delay: Option<Duration> = None;
                let keep_going = this
                    .update(cx, |app, cx| {
                        let Some(session) = app.sessions.get_mut(&entry_id) else {
                            return false;
                        };
                        let is_ssh = session.is_ssh;
                        let waiting_preflight = session.is_aws_parallel_waiting_preflight;
                        let restart_on_exit = session.restart_on_exit;
                        let Some(pane) = session.pane_by_id_mut(pane_id) else {
                            return false;
                        };

                        match signal {
                            WorkerSignal::FrameReady => {
                                pane.refresh_snapshot();
                                if is_ssh && pane.status == EntryRuntimeStatus::Connecting {
                                    pane.status = EntryRuntimeStatus::Running;
                                }
                                cx.notify();
                                true
                            }
                            WorkerSignal::Exited(code) => {
                                pane.refresh_snapshot();
                                pane.worker = None;
                                pane.exit_code = Some(code);

                                let preflight_fanout = pane.is_aws_preflight && waiting_preflight;

                                if preflight_fanout && code == 0 {
                                    app.launch_aws_parallel_panes(&entry_id, cx);
                                    return false;
                                }

                                pane.status = EntryRuntimeStatus::Disconnected;
                                if preflight_fanout {
                                    pane.last_error =
                                        Some(format!("Pre-flight setup failed (exit {code})"));
                                }

                                if restart_on_exit && !is_ssh {
                                    restart_delay = Some(session.next_restart_backoff());
                                }
                                app.ensure_uptime_ticker(cx);
                                cx.notify();
                                false
                            }
                        }
                    })
                    .unwrap_or(false);

                if let Some(delay) = restart_delay {
                    cx.background_executor().timer(delay).await;
                    let _ = this.update(cx, |app, cx| {
                        if app.sessions.get(&entry_id).is_some() {
                            app.start_entry(&entry_id, cx);
                        }
                    });
                }

                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn launch_aws_parallel_panes(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        let Some(entry) = self
            .config
            .entries
            .iter()
            .find(|e| e.id == entry_id)
            .cloned()
        else {
            return;
        };
        let scrollback = self.config.preferences.scrollback_lines;
        let receivers =
            self.sessions
                .launch_aws_parallel_steps(&entry, DEFAULT_COLS, DEFAULT_ROWS, scrollback);

        if let Some((first_id, _)) = receivers.first() {
            self.focused_pane_ids.insert(entry.id.clone(), *first_id);
        }
        self.maximized_pane_ids.remove(&entry.id);

        for (pane_id, rx) in receivers {
            self.spawn_worker_listener(entry.id.clone(), pane_id, rx, cx);
        }

        self.ensure_uptime_ticker(cx);
        cx.notify();
    }

    fn stop_entry(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        self.sessions.stop_entry(entry_id);
        self.focused_pane_ids.remove(entry_id);
        self.maximized_pane_ids.remove(entry_id);
        self.ensure_uptime_ticker(cx);
        cx.notify();
    }

    fn restart_entry(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        self.stop_entry(entry_id, cx);
        self.start_entry(entry_id, cx);
    }

    fn stop_all(&mut self, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.sessions.stop_all();
        self.focused_pane_ids.clear();
        self.maximized_pane_ids.clear();
        self.last_pane_sizes.clear();
        self.ensure_uptime_ticker(cx);
        cx.notify();
    }

    /// Returns `true` if the app can quit immediately (no running sessions).
    /// When sessions are still running, opens the in-app quit confirmation dialog and returns `false`.
    pub fn request_quit_or_confirm(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.sessions.has_active_sessions() {
            return true;
        }
        self.context_menu = None;
        self.confirming_quit = true;
        cx.notify();
        false
    }

    fn confirm_quit(&mut self, cx: &mut Context<Self>) {
        self.confirming_quit = false;
        self.shutdown_all_sessions_sync();
        cx.quit();
    }

    /// Synchronously stops and reaps every running session and its PTY process group.
    /// Called on window close and app quit so zero stray SSH/AWS/command processes remain.
    pub fn shutdown_all_sessions_sync(&mut self) {
        self.uptime_task = None;
        self.context_menu = None;
        self.confirming_quit = false;
        self.sessions.stop_all_sync();
        self.focused_pane_ids.clear();
        self.maximized_pane_ids.clear();
        self.last_pane_sizes.clear();
    }

    /// Resizes each live pane's PTY (`TIOCSWINSZ`) and `libghostty-vt` grid to fit its actual
    /// rendered viewport so the bottom shell prompt is never clipped off-screen.
    fn sync_active_pane_sizes(
        &mut self,
        entry_id: &str,
        viewport: gpui::Size<Pixels>,
        show_inline_sidebar: bool,
        narrow: bool,
        layout: MultiHostLayout,
        broadcast_enabled: bool,
    ) {
        let is_maximized = self.maximized_pane_ids.contains_key(entry_id);
        let Some(session) = self.sessions.get(entry_id) else {
            return;
        };
        let pane_count = session.panes.len();
        if pane_count == 0 {
            return;
        }
        let vw = f32::from(viewport.width);
        let vh = f32::from(viewport.height);

        let updates: Vec<(PaneId, u16, u16)> = session
            .panes
            .iter()
            .filter_map(|pane| {
                let has_footer = matches!(
                    pane.status,
                    EntryRuntimeStatus::Connecting | EntryRuntimeStatus::Disconnected
                );
                let (cols, rows) = compute_pane_grid_size(
                    vw,
                    vh,
                    show_inline_sidebar,
                    narrow,
                    pane_count,
                    layout,
                    is_maximized,
                    broadcast_enabled,
                    has_footer,
                );
                if self.last_pane_sizes.get(&pane.id) != Some(&(cols, rows)) {
                    pane.resize(cols, rows);
                    Some((pane.id, cols, rows))
                } else {
                    None
                }
            })
            .collect();

        for (pid, cols, rows) in updates {
            self.last_pane_sizes.insert(pid, (cols, rows));
        }
    }

    fn toggle_theme(&mut self, window: &Window, cx: &mut Context<Self>) {
        let currently_dark = self.current_theme(window).is_dark;
        self.config.preferences.theme = if currently_dark {
            ThemePreference::Light
        } else {
            ThemePreference::Dark
        };
        self.persist();
        cx.notify();
    }

    fn active_pane_id(&self, entry_id: &str) -> Option<PaneId> {
        let session = self.sessions.get(entry_id)?;
        let focused = self.focused_pane_ids.get(entry_id).copied();
        focused
            .filter(|id| session.pane_by_id(*id).is_some())
            .or_else(|| session.panes.first().map(|p| p.id))
    }

    fn cycle_pane_focus(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        let Some(eid) = self.selected_id.clone() else {
            return;
        };
        let Some(session) = self.sessions.get(&eid) else {
            return;
        };
        let count = session.panes.len();
        if count <= 1 {
            return;
        }
        let current_idx = self
            .active_pane_id(&eid)
            .and_then(|pid| session.panes.iter().position(|p| p.id == pid))
            .unwrap_or(0);
        let next_idx = ((current_idx as isize + delta).rem_euclid(count as isize)) as usize;
        if let Some(next_pane) = session.panes.get(next_idx) {
            self.focused_pane_ids.insert(eid, next_pane.id);
            cx.notify();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        if self.confirming_quit {
            if ks.key == "escape" {
                self.confirming_quit = false;
                cx.notify();
            } else if ks.key == "enter" {
                self.confirm_quit(cx);
            }
            return;
        }

        if ks.key == "escape" {
            if self.modal.is_some() {
                self.modal = None;
                cx.notify();
                return;
            }
            if self.context_menu.is_some() {
                self.context_menu = None;
                cx.notify();
                return;
            }
            if self.drawer_open {
                self.drawer_open = false;
                cx.notify();
                return;
            }
            if let Some(eid) = self.selected_id.clone()
                && self.maximized_pane_ids.remove(&eid).is_some()
            {
                cx.notify();
                return;
            }
        }

        if ks.modifiers.control && ks.key == "tab" {
            self.cycle_pane_focus(if ks.modifiers.shift { -1 } else { 1 }, cx);
            return;
        }

        if ks.modifiers.platform {
            match ks.key.as_str() {
                "q" => {
                    if self.request_quit_or_confirm(cx) {
                        self.shutdown_all_sessions_sync();
                        cx.quit();
                    }
                    return;
                }
                "[" => {
                    self.cycle_pane_focus(-1, cx);
                    return;
                }
                "]" => {
                    self.cycle_pane_focus(1, cx);
                    return;
                }
                "n" => {
                    self.open_new_modal(cx);
                    return;
                }
                "f" => {
                    let handle = self.filter_input.read(cx).focus_handle(cx);
                    window.focus(&handle);
                    return;
                }
                "b" => {
                    let narrow = window.viewport_size().width < px(NARROW_BREAKPOINT_PX);
                    if narrow {
                        self.drawer_open = !self.drawer_open;
                    } else {
                        self.config.preferences.sidebar_open =
                            !self.config.preferences.sidebar_open;
                        self.persist();
                    }
                    cx.notify();
                    return;
                }
                "enter" => {
                    if self.modal.is_none()
                        && let Some(id) = self.selected_id.clone()
                    {
                        self.toggle_run(&id, cx);
                    }
                    return;
                }
                "w" => {
                    if self.modal.is_none()
                        && let Some(eid) = self.selected_id.clone()
                        && let Some(pid) = self.active_pane_id(&eid)
                    {
                        self.close_pane(&eid, pid, cx);
                    }
                    return;
                }
                k if k.len() == 1 && k.as_bytes()[0].is_ascii_digit() && k != "0" => {
                    let idx = (k.as_bytes()[0] - b'1') as usize;
                    if let Some(eid) = self.selected_id.clone()
                        && let Some(session) = self.sessions.get(&eid)
                        && let Some(pane) = session.panes.get(idx)
                    {
                        self.focused_pane_ids.insert(eid, pane.id);
                        cx.notify();
                    }
                    return;
                }
                _ => {}
            }
        }

        // Forward keyboard input to the focused pane (or fan out to all included hosts when Broadcast is on).
        if self.modal.is_none()
            && let Some(entry_id) = self.selected_id.clone()
            && let Some(pane_id) = self.active_pane_id(&entry_id)
            && let Some(session) = self.sessions.get(&entry_id)
            && let Some(pane) = session.pane_by_id(pane_id)
        {
            let broadcast = self
                .active_broadcast
                .get(&entry_id)
                .copied()
                .unwrap_or(false);
            let visible_text = pane.snapshot.lines.join("\n");
            if let Some(bytes) =
                encode_key_event(event, &visible_text, pane.snapshot.bracketed_paste, cx)
            {
                session.dispatch_input(pane_id, &bytes, broadcast);
            }
        }
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.scrollbar_drag.as_mut() else {
            return;
        };
        if !event.dragging() {
            self.scrollbar_drag = None;
            cx.notify();
            return;
        }
        match drag {
            AppScrollbarDrag::Sidebar {
                start_y,
                start_offset,
                max_offset,
                travel_px,
            } => {
                let dy = f32::from(event.position.y) - *start_y;
                let ny = (*start_offset + (dy / *travel_px) * *max_offset).clamp(0.0, *max_offset);
                self.sidebar_scroll.set_offset(point(px(0.0), px(-ny)));
                window.refresh();
                cx.notify();
            }
            AppScrollbarDrag::Terminal {
                entry_id,
                pane_id,
                start_y,
                start_offset,
                last_sent_offset,
                max_offset,
                travel_px,
            } => {
                let dy = f32::from(event.position.y) - *start_y;
                let target = (*start_offset + (dy / *travel_px) * *max_offset)
                    .clamp(0.0, *max_offset)
                    .round() as i64;
                let delta = (target - *last_sent_offset) as isize;
                if delta != 0 {
                    *last_sent_offset = target;
                    if let Some(session) = self.sessions.get(entry_id)
                        && let Some(pane) = session.pane_by_id(*pane_id)
                    {
                        pane.scroll_delta(delta);
                    }
                }
            }
        }
    }

    fn on_mouse_up(&mut self, _event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.scrollbar_drag.take().is_some() {
            cx.notify();
        }
    }

    fn render_context_menu(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let entry = self.config.entries.iter().find(|e| e.id == menu.entry_id)?;
        let entry_id = entry.id.clone();
        let is_active = self.sessions.status_for(&entry_id) != EntryRuntimeStatus::Stopped;

        let id_toggle = entry_id.clone();
        let id_restart = entry_id.clone();
        let id_edit = entry_id.clone();
        let id_dup = entry_id.clone();
        let id_del = entry_id;

        Some(
            div()
                .id("context-menu-overlay")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .absolute()
                        .left(menu.position.x)
                        .top(menu.position.y)
                        .w(px(176.0))
                        .py(px(5.0))
                        .rounded(px(8.0))
                        .bg(theme.bg_modal)
                        .border_1()
                        .border_color(theme.border_strong)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(ctx_item(
                            "ctx-start-stop",
                            if is_active { "■  Stop" } else { "▶  Start" },
                            theme.text_primary,
                            theme,
                            cx.listener(move |this, _, _, cx| {
                                this.toggle_run(&id_toggle, cx);
                            }),
                        ))
                        .child(ctx_item(
                            "ctx-restart",
                            "↻  Restart",
                            theme.text_primary,
                            theme,
                            cx.listener(move |this, _, _, cx| {
                                this.restart_entry(&id_restart, cx);
                            }),
                        ))
                        .child(div().my(px(4.0)).h(px(1.0)).bg(theme.border_subtle))
                        .child(ctx_item(
                            "ctx-edit",
                            "✎  Edit...",
                            theme.text_primary,
                            theme,
                            cx.listener(move |this, _, _, cx| {
                                this.open_edit_modal(&id_edit, cx);
                            }),
                        ))
                        .child(ctx_item(
                            "ctx-duplicate",
                            "⧉  Duplicate",
                            theme.text_primary,
                            theme,
                            cx.listener(move |this, _, _, cx| {
                                this.duplicate_entry(&id_dup, cx);
                            }),
                        ))
                        .child(div().my(px(4.0)).h(px(1.0)).bg(theme.border_subtle))
                        .child(ctx_item(
                            "ctx-delete",
                            "Delete...",
                            theme.danger_red,
                            theme,
                            cx.listener(move |this, _, _, cx| {
                                this.open_edit_modal(&id_del, cx);
                            }),
                        )),
                )
                .into_any_element(),
        )
    }

    fn render_quit_confirm_modal(
        &self,
        running_count: usize,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.confirming_quit {
            return None;
        }

        let session_label = if running_count == 1 {
            "1 session is still running".to_string()
        } else {
            format!("{running_count} sessions are still running")
        };

        Some(
            div()
                .id("quit-confirm-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.bg_modal_backdrop)
                .p(px(20.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.confirming_quit = false;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("quit-confirm-card")
                        .flex()
                        .flex_col()
                        .w(px(440.0))
                        .rounded(px(12.0))
                        .bg(theme.bg_modal)
                        .border_1()
                        .border_color(theme.border_strong)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_shrink_0()
                                .gap(px(8.0))
                                .px(px(20.0))
                                .py(px(18.0))
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child("Quit Shellbay?"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .line_height(px(18.0))
                                        .text_color(theme.text_secondary)
                                        .child(format!(
                                            "{session_label}. Quitting will close all active connections and stop every running process."
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .justify_end()
                                .gap(px(8.0))
                                .px(px(20.0))
                                .py(px(14.0))
                                .border_t_1()
                                .border_color(theme.border_subtle)
                                .child(
                                    div()
                                        .id("quit-confirm-cancel-btn")
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .h(px(30.0))
                                        .px(px(14.0))
                                        .rounded(px(6.0))
                                        .bg(theme.bg_surface)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .text_xs()
                                        .text_color(theme.text_primary)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme.bg_surface_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.confirming_quit = false;
                                                cx.notify();
                                            }),
                                        )
                                        .child("Cancel"),
                                )
                                .child(
                                    div()
                                        .id("quit-confirm-quit-btn")
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .h(px(30.0))
                                        .px(px(14.0))
                                        .rounded(px(6.0))
                                        .bg(theme.danger_red)
                                        .text_color(gpui::rgb(0xFFFFFF))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .hover(|s| s.opacity(0.9))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.confirm_quit(cx);
                                            }),
                                        )
                                        .child("Quit & stop all"),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_active_terminal_area(
        &self,
        entry_id: &str,
        layout: MultiHostLayout,
        broadcast_enabled: bool,
        narrow: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(session) = self.sessions.get(entry_id) else {
            return div().flex_1().bg(theme.bg_terminal).into_any_element();
        };

        let app_entity = cx.entity().clone();
        let eid1 = entry_id.to_string();
        let eid2 = entry_id.to_string();
        let eid3 = entry_id.to_string();
        let eid3b = entry_id.to_string();
        let eid4 = entry_id.to_string();
        let eid5 = entry_id.to_string();
        let eid6 = entry_id.to_string();
        let eid7 = entry_id.to_string();

        let e1 = app_entity.clone();
        let e2 = app_entity.clone();
        let e3 = app_entity.clone();
        let e3b = app_entity.clone();
        let e4 = app_entity.clone();
        let e5 = app_entity.clone();
        let e6 = app_entity.clone();
        let e7 = app_entity;

        let dragging_scrollbar_pane_id = match &self.scrollbar_drag {
            Some(AppScrollbarDrag::Terminal {
                entry_id: drag_eid,
                pane_id,
                ..
            }) if drag_eid == entry_id => Some(*pane_id),
            _ => None,
        };

        render_session_panes(
            MultiHostProps {
                entry_id,
                session,
                layout,
                broadcast_enabled,
                focused_pane_id: self.focused_pane_ids.get(entry_id).copied(),
                maximized_pane_id: self.maximized_pane_ids.get(entry_id).copied(),
                dragging_scrollbar_pane_id,
                narrow,
            },
            theme,
            MultiHostCallbacks {
                on_focus_pane: Rc::new(move |pid, window, cx| {
                    e1.update(cx, |this, cx| {
                        this.focused_pane_ids.insert(eid1.clone(), pid);
                        window.focus(&this.focus_handle);
                        cx.notify();
                    });
                }),
                on_input_pane: Rc::new(move |pid, bytes, _, cx| {
                    e2.update(cx, |this, _| {
                        let bcast = this.active_broadcast.get(&eid2).copied().unwrap_or(false);
                        if let Some(s) = this.sessions.get(&eid2) {
                            s.dispatch_input(pid, &bytes, bcast);
                        }
                    });
                }),
                on_scroll_pane: Rc::new(move |pid, delta, _, cx| {
                    e3.update(cx, |this, _| {
                        if let Some(s) = this.sessions.get(&eid3)
                            && let Some(p) = s.pane_by_id(pid)
                        {
                            p.scroll_delta(delta);
                        }
                    });
                }),
                on_thumb_drag_start: Rc::new(
                    move |pid, start_y, start_offset, max_offset, travel_px, _, cx| {
                        e3b.update(cx, |this, cx| {
                            this.scrollbar_drag = Some(AppScrollbarDrag::Terminal {
                                entry_id: eid3b.clone(),
                                pane_id: pid,
                                start_y,
                                start_offset,
                                last_sent_offset: start_offset.round() as i64,
                                max_offset,
                                travel_px,
                            });
                            cx.notify();
                        });
                    },
                ),
                on_close_pane: Rc::new(move |pid, _, cx| {
                    e4.update(cx, |this, cx| {
                        this.close_pane(&eid4, pid, cx);
                    });
                }),
                on_reconnect_pane: Rc::new(move |pid, _, cx| {
                    e5.update(cx, |this, cx| {
                        this.reconnect_pane(&eid5, pid, cx);
                    });
                }),
                on_toggle_maximize: Rc::new(move |pid, _, cx| {
                    e6.update(cx, |this, cx| {
                        if this.maximized_pane_ids.get(&eid6).copied() == Some(pid) {
                            this.maximized_pane_ids.remove(&eid6);
                        } else {
                            this.maximized_pane_ids.insert(eid6.clone(), pid);
                            this.focused_pane_ids.insert(eid6.clone(), pid);
                        }
                        cx.notify();
                    });
                }),
                on_toggle_broadcast_exclude: Rc::new(move |pid, _, cx| {
                    e7.update(cx, |this, cx| {
                        if let Some(s) = this.sessions.get_mut(&eid7)
                            && let Some(p) = s.pane_by_id_mut(pid)
                        {
                            p.broadcast_excluded = !p.broadcast_excluded;
                            cx.notify();
                        }
                    });
                }),
            },
        )
    }
}

fn ctx_item(
    id: &'static str,
    label: &'static str,
    color: gpui::Rgba,
    theme: Theme,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .w_full()
        .px(px(12.0))
        .py(px(6.0))
        .text_xs()
        .text_color(color)
        .cursor_pointer()
        .hover(|s| s.bg(theme.bg_surface_hover))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label)
        .into_any_element()
}

impl Render for ShellbayApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.current_theme(window);
        let narrow = window.viewport_size().width < px(NARROW_BREAKPOINT_PX);
        let show_inline_sidebar = !narrow && self.config.preferences.sidebar_open;
        let statuses = self.status_map();
        let connected_counts = self.sessions.connected_counts();
        let running_count = self.sessions.running_count();

        let app_entity = cx.entity().clone();

        let is_dragging_sidebar =
            matches!(self.scrollbar_drag, Some(AppScrollbarDrag::Sidebar { .. }));
        let make_sidebar = |is_drawer: bool, cx: &mut Context<Self>| {
            let e1 = app_entity.clone();
            let e2 = app_entity.clone();
            let e3 = app_entity.clone();
            let e4 = app_entity.clone();
            let e5 = app_entity.clone();
            let e6 = app_entity.clone();
            let e7 = app_entity.clone();

            let props = SidebarProps {
                entries: &self.config.entries,
                filter_query: &self.filter_query,
                selected_id: self.selected_id.as_deref(),
                hovered_id: self.hovered_id.as_deref(),
                statuses: &statuses,
                connected_counts: &connected_counts,
                running_count,
                is_drawer,
                is_dragging_scrollbar: is_dragging_sidebar,
            };

            render_sidebar(
                props,
                &self.filter_input,
                &self.sidebar_scroll,
                theme,
                window,
                cx,
                SidebarCallbacks {
                    on_select: Rc::new(move |id, _, cx| {
                        e1.update(cx, |this, cx| {
                            this.selected_id = Some(id);
                            this.drawer_open = false;
                            cx.notify();
                        });
                    }),
                    on_hover: Rc::new(move |id, _, cx| {
                        e2.update(cx, |this, cx| {
                            if this.hovered_id != id {
                                this.hovered_id = id;
                                cx.notify();
                            }
                        });
                    }),
                    on_toggle_run: Rc::new(move |id, _, cx| {
                        e3.update(cx, |this, cx| this.toggle_run(&id, cx));
                    }),
                    on_context_menu: Rc::new(move |id, pos, _, cx| {
                        e4.update(cx, |this, cx| {
                            this.selected_id = Some(id.clone());
                            this.context_menu = Some(ContextMenuState {
                                entry_id: id,
                                position: pos,
                            });
                            cx.notify();
                        });
                    }),
                    on_stop_all: Rc::new(move |_, cx| {
                        e5.update(cx, |this, cx| this.stop_all(cx));
                    }),
                    on_new_entry: Rc::new(move |_, cx| {
                        e6.update(cx, |this, cx| {
                            this.drawer_open = false;
                            this.open_new_modal(cx);
                        });
                    }),
                    on_thumb_drag_start: Rc::new(
                        move |start_y, start_offset, max_offset, travel_px, _, cx| {
                            e7.update(cx, |this, cx| {
                                this.scrollbar_drag = Some(AppScrollbarDrag::Sidebar {
                                    start_y,
                                    start_offset,
                                    max_offset,
                                    travel_px,
                                });
                                cx.notify();
                            });
                        },
                    ),
                },
            )
        };

        let inline_sidebar = if show_inline_sidebar {
            Some(make_sidebar(false, cx))
        } else {
            None
        };

        let drawer_sidebar = if narrow && self.drawer_open {
            Some(make_sidebar(true, cx))
        } else {
            None
        };

        let selected_clone = self.selected_entry().cloned();
        let selected_status = selected_clone
            .as_ref()
            .map(|e| self.sessions.status_for(&e.id))
            .unwrap_or(EntryRuntimeStatus::Stopped);
        let selected_uptime = selected_clone
            .as_ref()
            .and_then(|e| self.sessions.get(&e.id))
            .map(|s| s.uptime_hms());
        let selected_layout = selected_clone
            .as_ref()
            .and_then(|e| self.active_layouts.get(&e.id).copied())
            .unwrap_or(MultiHostLayout::Splits);
        let selected_broadcast = selected_clone
            .as_ref()
            .and_then(|e| self.active_broadcast.get(&e.id).copied())
            .unwrap_or(false);

        let h1 = app_entity.clone();
        let h2 = app_entity.clone();
        let h3 = app_entity.clone();
        let h4 = app_entity.clone();
        let h5 = app_entity.clone();
        let h6 = app_entity.clone();
        let h7 = app_entity.clone();

        let header = render_header(
            HeaderProps {
                entry: selected_clone.as_ref(),
                status: selected_status,
                uptime: selected_uptime,
                layout: selected_layout,
                broadcast_enabled: selected_broadcast,
                narrow,
                is_dark: theme.is_dark,
            },
            theme,
            HeaderCallbacks {
                on_toggle_sidebar: Box::new(move |window, cx| {
                    let is_narrow = window.viewport_size().width < px(NARROW_BREAKPOINT_PX);
                    h1.update(cx, |this, cx| {
                        if is_narrow {
                            this.drawer_open = !this.drawer_open;
                        } else {
                            this.config.preferences.sidebar_open =
                                !this.config.preferences.sidebar_open;
                            this.persist();
                        }
                        cx.notify();
                    });
                }),
                on_set_layout: Box::new(move |layout, _, cx| {
                    h2.update(cx, |this, cx| {
                        if let Some(id) = this.selected_id.clone() {
                            this.active_layouts.insert(id.clone(), layout);
                            this.maximized_pane_ids.remove(&id);
                            cx.notify();
                        }
                    });
                }),
                on_toggle_broadcast: Box::new(move |_, cx| {
                    h3.update(cx, |this, cx| {
                        if let Some(id) = this.selected_id.clone() {
                            let val = this.active_broadcast.entry(id).or_insert(false);
                            *val = !*val;
                            cx.notify();
                        }
                    });
                }),
                on_restart: Box::new(move |_, cx| {
                    h4.update(cx, |this, cx| {
                        if let Some(id) = this.selected_id.clone() {
                            this.restart_entry(&id, cx);
                        }
                    });
                }),
                on_edit: Box::new(move |_, cx| {
                    h5.update(cx, |this, cx| {
                        if let Some(id) = this.selected_id.clone() {
                            this.open_edit_modal(&id, cx);
                        }
                    });
                }),
                on_start_stop: Box::new(move |_, cx| {
                    h6.update(cx, |this, cx| {
                        if let Some(id) = this.selected_id.clone() {
                            this.toggle_run(&id, cx);
                        }
                    });
                }),
                on_toggle_theme: Box::new(move |window, cx| {
                    h7.update(cx, |this, cx| this.toggle_theme(window, cx));
                }),
            },
        );

        let content_body: AnyElement = match &selected_clone {
            Some(entry) if selected_status == EntryRuntimeStatus::Stopped => {
                let start_entity = app_entity.clone();
                let entry_id = entry.id.clone();
                render_stopped_card(entry, theme, move |_, cx| {
                    start_entity.update(cx, |this, cx| this.start_entry(&entry_id, cx));
                })
            }
            Some(entry) => {
                self.sync_active_pane_sizes(
                    &entry.id,
                    window.viewport_size(),
                    show_inline_sidebar,
                    narrow,
                    selected_layout,
                    selected_broadcast,
                );
                self.render_active_terminal_area(
                    &entry.id,
                    selected_layout,
                    selected_broadcast,
                    narrow,
                    theme,
                    cx,
                )
            }
            None => div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .bg(theme.bg_terminal)
                .text_sm()
                .text_color(theme.text_muted)
                .child("No entries yet. Click + New entry to add a command, SSH connection, or AWS session.")
                .into_any_element(),
        };

        let modal_el = self
            .modal
            .as_ref()
            .map(|(modal, _)| modal.update(cx, |m, cx| m.render_with_theme(theme, window, cx)));
        let quit_modal_el = self.render_quit_confirm_modal(running_count, theme, cx);
        let context_menu_el = self.render_context_menu(theme, cx);

        div()
            .relative()
            .flex()
            .size_full()
            .bg(theme.bg_window)
            .text_color(theme.text_primary)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .children(inline_sidebar)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .child(header)
                    .child(content_body),
            )
            // Narrow-width slide-over sidebar drawer (ui/19)
            .when_some(drawer_sidebar, |el, drawer| {
                el.child(
                    div()
                        .id("mobile-drawer-backdrop")
                        .absolute()
                        .inset_0()
                        .flex()
                        .bg(theme.bg_modal_backdrop)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.drawer_open = false;
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .h_full()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(drawer),
                        ),
                )
            })
            .children(context_menu_el)
            .children(modal_el)
            .children(quit_modal_el)
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_pane_grid_size(
    viewport_w: f32,
    viewport_h: f32,
    show_inline_sidebar: bool,
    narrow: bool,
    pane_count: usize,
    layout: MultiHostLayout,
    is_maximized: bool,
    broadcast_enabled: bool,
    has_footer_bar: bool,
) -> (u16, u16) {
    let sidebar_w = if show_inline_sidebar { 244.0 } else { 0.0 };
    let header_h = if narrow { 92.0 } else { 52.0 };
    let banner_h = if broadcast_enabled && pane_count > 1 {
        32.0
    } else {
        0.0
    };
    let tabs_h = if layout == MultiHostLayout::Tabs && pane_count > 1 && !is_maximized {
        34.0
    } else {
        0.0
    };

    let avail_w = (viewport_w - sidebar_w).max(200.0);
    let avail_h = (viewport_h - header_h - banner_h - tabs_h).max(120.0);

    let (g_cols, g_rows) = if pane_count <= 1 || is_maximized || layout == MultiHostLayout::Tabs {
        (1usize, 1usize)
    } else {
        let c = grid_columns(pane_count, narrow).max(1);
        (c, pane_count.div_ceil(c).max(1))
    };

    let pane_w = avail_w / (g_cols as f32);
    let pane_h = avail_h / (g_rows as f32);

    let pane_header_h = 32.0;
    let pane_footer_h = if has_footer_bar { 40.0 } else { 0.0 };
    let pad_x = 32.0;
    let pad_y = 22.0;

    let cols = (((pane_w - pad_x).max(120.0)) / 7.5).floor() as u16;
    let rows = (((pane_h - pane_header_h - pane_footer_h - pad_y).max(54.0)) / 18.0).floor() as u16;

    (cols.max(20), rows.max(3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_grid_size_fits_single_and_split_viewports_without_clipping() {
        let (c1, r1) = compute_pane_grid_size(
            1240.0,
            780.0,
            true,
            false,
            1,
            MultiHostLayout::Splits,
            false,
            false,
            false,
        );
        assert!(c1 >= 100 && r1 >= 30, "single pane: {c1}x{r1}");

        // 2x2 split on 1240x780 must shrink rows so bottom prompt stays visible
        let (c4, r4) = compute_pane_grid_size(
            1240.0,
            780.0,
            true,
            false,
            4,
            MultiHostLayout::Splits,
            false,
            true,
            false,
        );
        assert!(
            r4 < r1 && (12..=20).contains(&r4),
            "2x2 split pane: {c4}x{r4}"
        );
        assert!(c4 < c1 && c4 >= 50, "2x2 split width: {c4}x{r4}");
    }
}
