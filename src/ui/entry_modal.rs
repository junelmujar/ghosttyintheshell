use crate::model::{
    AwsCommandStep, AwsExecutionMode, AwsSessionConfig, CommandConfig, Entry, EntryCategory,
    EntryId, EntryKind, Folder, FolderId, MultiHostLayout, SshConfig, SshHost, default_ssh_port,
    format_aws_preview, format_command_preview, format_ssh_preview, generate_entry_id,
    generate_folder_id, parse_ssh_host_paste, validate_aws_profile, validate_aws_region,
};
use crate::theme::Theme;
use crate::ui::text_input::{TextInput, TextInputEvent, next_tab_index};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollDelta, ScrollHandle,
    ScrollWheelEvent, SharedString, Subscription, Window, div, point, prelude::*, px,
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryTypeTab {
    Command,
    Ssh,
    AwsSession,
}

#[derive(Debug, Clone)]
pub enum EntryModalEvent {
    Saved(Box<Entry>),
    Duplicated(EntryId),
    FolderCreated(Folder),
    Deleted(EntryId),
    Cancelled,
}

#[derive(Debug, Clone, Copy)]
enum ModalScrollbarDrag {
    BodyV {
        start_y: f32,
        start_offset: f32,
        max_offset: f32,
        travel_px: f32,
    },
    RunsV {
        start_y: f32,
        start_offset: f32,
        max_offset: f32,
        travel_px: f32,
    },
    RunsH {
        start_x: f32,
        start_offset: f32,
        max_offset: f32,
        travel_px: f32,
    },
}

struct HostRowInputs {
    id: usize,
    user: Entity<TextInput>,
    host: Entity<TextInput>,
    port: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

struct AwsCommandRowInputs {
    id: usize,
    label: Entity<TextInput>,
    command: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

/// Modal dialog for creating and editing Command, SSH, or AWS Session entries, matching
/// `ui/10-new-entry-command.png`, `ui/11-new-entry-ssh.png`, `ui/12-edit-entry.png`,
/// `ui/13-delete-confirm.png`, and `ui/17-light-edit-entry.png`.
pub struct EntryModal {
    editing_id: Option<EntryId>,
    original_name: Option<String>,
    folder_id: Option<FolderId>,
    available_folders: Vec<Folder>,
    creating_folder: bool,
    new_folder_name: Entity<TextInput>,
    last_run_epoch_secs: Option<u64>,
    entry_type: EntryTypeTab,

    // Shared
    name: Entity<TextInput>,

    // Command fields
    command: Entity<TextInput>,
    working_dir: Entity<TextInput>,
    environment: Entity<TextInput>,
    restart_on_exit: bool,

    // SSH fields
    next_row_id: usize,
    host_rows: Vec<HostRowInputs>,
    identity_file: Entity<TextInput>,
    extra_options: Entity<TextInput>,
    default_layout: MultiHostLayout,
    broadcast_on_start: bool,

    // AWS Session fields
    aws_profile: Entity<TextInput>,
    aws_region: Entity<TextInput>,
    aws_working_dir: Entity<TextInput>,
    aws_setup_commands: Entity<TextInput>,
    aws_env: BTreeMap<String, String>,
    aws_command_rows: Vec<AwsCommandRowInputs>,
    aws_execution_mode: AwsExecutionMode,
    aws_default_layout: MultiHostLayout,
    aws_broadcast_on_start: bool,

    // Focus & UI state
    modal_focus_handle: FocusHandle,
    needs_initial_focus: bool,
    restart_checkbox_focus: FocusHandle,
    ssh_broadcast_focus: FocusHandle,
    aws_broadcast_focus: FocusHandle,
    cancel_btn_focus: FocusHandle,
    save_btn_focus: FocusHandle,
    body_scroll: ScrollHandle,
    runs_scroll_x: f32,
    runs_scroll_y: f32,
    scrollbar_drag: Option<ModalScrollbarDrag>,
    confirming_delete: bool,
    validation_error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

enum TabTarget {
    Input(Entity<TextInput>),
    Control(FocusHandle),
}

impl EventEmitter<EntryModalEvent> for EntryModal {}

impl EntryModal {
    pub fn new_entry(folders: Vec<Folder>, cx: &mut Context<Self>) -> Self {
        Self::build(None, EntryCategory::Command, None, folders, cx)
    }

    pub fn new_entry_in(
        category: EntryCategory,
        folder_id: Option<FolderId>,
        folders: Vec<Folder>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(None, category, folder_id, folders, cx)
    }

    pub fn edit_entry(entry: &Entry, folders: Vec<Folder>, cx: &mut Context<Self>) -> Self {
        Self::build(
            Some(entry),
            entry.category(),
            entry.folder_id.clone(),
            folders,
            cx,
        )
    }

    fn build(
        existing: Option<&Entry>,
        initial_category: EntryCategory,
        initial_folder_id: Option<FolderId>,
        available_folders: Vec<Folder>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions = Vec::new();

        let editing_id = existing.map(|e| e.id.clone());
        let original_name = existing.map(|e| e.name.clone());
        let folder_id = existing
            .and_then(|e| e.folder_id.clone())
            .or(initial_folder_id);
        let last_run_epoch_secs = existing.and_then(|e| e.last_run_epoch_secs);

        let mut entry_type = match initial_category {
            EntryCategory::Command => EntryTypeTab::Command,
            EntryCategory::Ssh => EntryTypeTab::Ssh,
            EntryCategory::AwsSession => EntryTypeTab::AwsSession,
        };
        let name_val = existing.map(|e| e.name.clone()).unwrap_or_default();

        // Command defaults
        let mut cmd_val = String::new();
        let mut dir_val = String::new();
        let mut env_val = String::new();
        let mut restart_on_exit = false;

        // SSH defaults
        let mut hosts_init = vec![SshHost::new(None, "", default_ssh_port())];
        let mut id_file_val = String::new();
        let mut extra_opts_val = String::new();
        let mut default_layout = MultiHostLayout::Splits;
        let mut broadcast_on_start = false;

        // AWS defaults
        let mut aws_profile_val = String::new();
        let mut aws_region_val = String::new();
        let mut aws_dir_val = String::new();
        let mut aws_setup_val = String::new();
        let mut aws_env = BTreeMap::new();
        let mut aws_steps_init = vec![AwsCommandStep::new(None, "")];
        let mut aws_execution_mode = AwsExecutionMode::Sequential;
        let mut aws_default_layout = MultiHostLayout::Splits;
        let mut aws_broadcast_on_start = false;

        if let Some(entry) = existing {
            match &entry.kind {
                EntryKind::Command(cmd) => {
                    entry_type = EntryTypeTab::Command;
                    cmd_val = cmd.command.clone();
                    dir_val = cmd.working_dir.clone().unwrap_or_default();
                    env_val = cmd
                        .env
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    restart_on_exit = cmd.restart_on_exit;
                }
                EntryKind::Ssh(ssh) => {
                    entry_type = EntryTypeTab::Ssh;
                    if !ssh.hosts.is_empty() {
                        hosts_init = ssh.hosts.clone();
                    }
                    id_file_val = ssh.identity_file.clone().unwrap_or_default();
                    extra_opts_val = ssh.extra_options.clone();
                    default_layout = ssh.default_layout;
                    broadcast_on_start = ssh.broadcast_on_start;
                }
                EntryKind::AwsSession(aws) => {
                    entry_type = EntryTypeTab::AwsSession;
                    aws_profile_val = aws.profile.clone().unwrap_or_default();
                    aws_region_val = aws.region.clone().unwrap_or_default();
                    aws_dir_val = aws.working_dir.clone().unwrap_or_default();
                    aws_setup_val = aws.setup_commands.join("\n");
                    aws_env = aws.env.clone();
                    if !aws.commands.is_empty() {
                        aws_steps_init = aws.commands.clone();
                    }
                    aws_execution_mode = aws.execution_mode;
                    aws_default_layout = aws.default_layout;
                    aws_broadcast_on_start = aws.broadcast_on_start;
                }
            }
        }

        let name = cx.new(|cx| TextInput::new("Storybook", cx).with_value(name_val));
        let command = cx.new(|cx| {
            TextInput::new("pnpm storybook", cx)
                .monospace(true)
                .with_value(cmd_val)
        });
        let working_dir = cx.new(|cx| {
            TextInput::new("~/code/storefront", cx)
                .monospace(true)
                .with_value(dir_val)
        });
        let environment = cx.new(|cx| {
            TextInput::new("PORT=6006", cx)
                .monospace(true)
                .multiline(true)
                .with_value(env_val)
        });
        let identity_file = cx.new(|cx| {
            TextInput::new("~/.ssh/ops_ed25519", cx)
                .monospace(true)
                .with_value(id_file_val)
        });
        let extra_options = cx.new(|cx| {
            TextInput::new("-A -L 5433:localhost:5432", cx)
                .monospace(true)
                .with_value(extra_opts_val)
        });

        let aws_profile = cx.new(|cx| {
            TextInput::new("prod-admin", cx)
                .monospace(true)
                .with_value(aws_profile_val)
        });
        let aws_region = cx.new(|cx| {
            TextInput::new("ap-southeast-2", cx)
                .monospace(true)
                .with_value(aws_region_val)
        });
        let aws_working_dir = cx.new(|cx| {
            TextInput::new("~/infra", cx)
                .monospace(true)
                .with_value(aws_dir_val)
        });
        let aws_setup_commands = cx.new(|cx| {
            TextInput::new("aws sso login", cx)
                .monospace(true)
                .multiline(true)
                .with_value(aws_setup_val)
        });
        let new_folder_name = cx.new(|cx| TextInput::new("New folder name", cx));

        for field in [
            &name,
            &command,
            &working_dir,
            &environment,
            &identity_file,
            &extra_options,
            &aws_profile,
            &aws_region,
            &aws_working_dir,
            &aws_setup_commands,
        ] {
            subscriptions.push(cx.subscribe(field, |this, _, event, cx| {
                if matches!(event, TextInputEvent::Changed(_)) {
                    this.validation_error = None;
                    cx.notify();
                }
            }));
        }
        subscriptions.push(
            cx.subscribe(&new_folder_name, |this, _, event, cx| match event {
                TextInputEvent::Changed(_) => {
                    this.validation_error = None;
                    cx.notify();
                }
                TextInputEvent::Submitted => {
                    this.confirm_inline_new_folder(cx);
                }
                TextInputEvent::Pasted(_) => {}
            }),
        );

        let mut modal = Self {
            editing_id,
            original_name,
            folder_id,
            available_folders,
            creating_folder: false,
            new_folder_name,
            last_run_epoch_secs,
            entry_type,
            name,
            command,
            working_dir,
            environment,
            restart_on_exit,
            next_row_id: 1,
            host_rows: Vec::new(),
            identity_file,
            extra_options,
            default_layout,
            broadcast_on_start,
            aws_profile,
            aws_region,
            aws_working_dir,
            aws_setup_commands,
            aws_env,
            aws_command_rows: Vec::new(),
            aws_execution_mode,
            aws_default_layout,
            aws_broadcast_on_start,
            modal_focus_handle: cx.focus_handle(),
            needs_initial_focus: true,
            restart_checkbox_focus: cx.focus_handle(),
            ssh_broadcast_focus: cx.focus_handle(),
            aws_broadcast_focus: cx.focus_handle(),
            cancel_btn_focus: cx.focus_handle(),
            save_btn_focus: cx.focus_handle(),
            body_scroll: ScrollHandle::new(),
            runs_scroll_x: 0.0,
            runs_scroll_y: 0.0,
            scrollbar_drag: None,
            confirming_delete: false,
            validation_error: None,
            _subscriptions: subscriptions,
        };

        for h in hosts_init {
            modal.push_host_row(h, cx);
        }
        for step in aws_steps_init {
            modal.push_aws_command_row(step, cx);
        }

        modal
    }

    fn tab_targets(&self) -> Vec<TabTarget> {
        tab_slot_order(
            self.entry_type,
            self.creating_folder,
            self.host_rows.len(),
            self.aws_command_rows.len(),
            self.aws_execution_mode,
        )
        .into_iter()
        .filter_map(|slot| match slot {
            TabSlot::Name => Some(TabTarget::Input(self.name.clone())),
            TabSlot::InlineNewFolder => Some(TabTarget::Input(self.new_folder_name.clone())),
            TabSlot::Command => Some(TabTarget::Input(self.command.clone())),
            TabSlot::WorkingDir => Some(TabTarget::Input(self.working_dir.clone())),
            TabSlot::Environment => Some(TabTarget::Input(self.environment.clone())),
            TabSlot::RestartCheckbox => {
                Some(TabTarget::Control(self.restart_checkbox_focus.clone()))
            }
            TabSlot::SshUser(idx) => self
                .host_rows
                .get(idx)
                .map(|r| TabTarget::Input(r.user.clone())),
            TabSlot::SshHost(idx) => self
                .host_rows
                .get(idx)
                .map(|r| TabTarget::Input(r.host.clone())),
            TabSlot::SshPort(idx) => self
                .host_rows
                .get(idx)
                .map(|r| TabTarget::Input(r.port.clone())),
            TabSlot::SshIdentityFile => Some(TabTarget::Input(self.identity_file.clone())),
            TabSlot::SshExtraOptions => Some(TabTarget::Input(self.extra_options.clone())),
            TabSlot::SshBroadcastCheckbox => {
                Some(TabTarget::Control(self.ssh_broadcast_focus.clone()))
            }
            TabSlot::AwsProfile => Some(TabTarget::Input(self.aws_profile.clone())),
            TabSlot::AwsRegion => Some(TabTarget::Input(self.aws_region.clone())),
            TabSlot::AwsWorkingDir => Some(TabTarget::Input(self.aws_working_dir.clone())),
            TabSlot::AwsSetupCommands => Some(TabTarget::Input(self.aws_setup_commands.clone())),
            TabSlot::AwsCmdLabel(idx) => self
                .aws_command_rows
                .get(idx)
                .map(|r| TabTarget::Input(r.label.clone())),
            TabSlot::AwsCmdCommand(idx) => self
                .aws_command_rows
                .get(idx)
                .map(|r| TabTarget::Input(r.command.clone())),
            TabSlot::AwsBroadcastCheckbox => {
                Some(TabTarget::Control(self.aws_broadcast_focus.clone()))
            }
            TabSlot::CancelBtn => Some(TabTarget::Control(self.cancel_btn_focus.clone())),
            TabSlot::SaveBtn => Some(TabTarget::Control(self.save_btn_focus.clone())),
        })
        .collect()
    }

    fn scroll_input_into_view(
        &self,
        input: &Entity<TextInput>,
        window: &mut Window,
        cx: &gpui::App,
    ) {
        let max_y = f32::from(self.body_scroll.max_offset().height);
        if max_y <= 0.5 {
            return;
        }
        let Some(input_bounds) = input.read(cx).last_bounds() else {
            return;
        };
        let vp = self.body_scroll.bounds();
        let vp_top = f32::from(vp.origin.y);
        let vp_bottom = vp_top + f32::from(vp.size.height);
        let in_top = f32::from(input_bounds.origin.y);
        let in_bottom = in_top + f32::from(input_bounds.size.height);
        let cur_y = (-f32::from(self.body_scroll.offset().y)).clamp(0.0, max_y);
        let pad = 16.0;

        let next_y = if in_top < vp_top + pad {
            (cur_y - (vp_top + pad - in_top)).clamp(0.0, max_y)
        } else if in_bottom > vp_bottom - pad {
            (cur_y + (in_bottom - (vp_bottom - pad))).clamp(0.0, max_y)
        } else {
            cur_y
        };
        if (next_y - cur_y).abs() > 0.5 {
            self.body_scroll.set_offset(point(px(0.0), px(-next_y)));
            window.refresh();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        if ks.modifiers.control || ks.modifiers.platform {
            return;
        }
        if ks.key == "tab" {
            let targets = self.tab_targets();
            let current = targets.iter().position(|target| match target {
                TabTarget::Input(ent) => ent.read(cx).focus_handle(cx).is_focused(window),
                TabTarget::Control(handle) => handle.is_focused(window),
            });
            if let Some(next_idx) = next_tab_index(current, targets.len(), ks.modifiers.shift) {
                match &targets[next_idx] {
                    TabTarget::Input(ent) => {
                        ent.update(cx, |input, cx| input.focus_and_reveal(window, cx));
                        self.scroll_input_into_view(ent, window, cx);
                    }
                    TabTarget::Control(handle) => {
                        window.focus(handle);
                    }
                }
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        if ks.key == "space" || ks.key == "enter" {
            if self.restart_checkbox_focus.is_focused(window) {
                self.restart_on_exit = !self.restart_on_exit;
                cx.notify();
                cx.stop_propagation();
            } else if self.ssh_broadcast_focus.is_focused(window) {
                self.broadcast_on_start = !self.broadcast_on_start;
                cx.notify();
                cx.stop_propagation();
            } else if self.aws_broadcast_focus.is_focused(window) {
                self.aws_broadcast_on_start = !self.aws_broadcast_on_start;
                cx.notify();
                cx.stop_propagation();
            } else if self.cancel_btn_focus.is_focused(window) {
                cx.emit(EntryModalEvent::Cancelled);
                cx.stop_propagation();
            } else if self.save_btn_focus.is_focused(window) {
                self.submit(cx);
                cx.stop_propagation();
            }
        }
    }

    fn active_category(&self) -> EntryCategory {
        match self.entry_type {
            EntryTypeTab::Command => EntryCategory::Command,
            EntryTypeTab::Ssh => EntryCategory::Ssh,
            EntryTypeTab::AwsSession => EntryCategory::AwsSession,
        }
    }

    fn set_entry_type(&mut self, next: EntryTypeTab, cx: &mut Context<Self>) {
        if self.entry_type != next {
            self.entry_type = next;
            self.folder_id = None;
            self.creating_folder = false;
        }
        self.validation_error = None;
        cx.notify();
    }

    fn confirm_inline_new_folder(&mut self, cx: &mut Context<Self>) {
        let name = self.new_folder_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.validation_error = Some("Folder name cannot be empty.".to_string());
            cx.notify();
            return;
        }
        let folder = Folder {
            id: generate_folder_id(),
            name,
            category: self.active_category(),
            collapsed: false,
        };
        self.folder_id = Some(folder.id.clone());
        self.available_folders.push(folder.clone());
        self.creating_folder = false;
        self.new_folder_name
            .update(cx, |input, cx| input.set_value(String::new(), cx));
        self.validation_error = None;
        cx.emit(EntryModalEvent::FolderCreated(folder));
        cx.notify();
    }

    fn push_host_row(&mut self, host: SshHost, cx: &mut Context<Self>) {
        let row_id = self.next_row_id;
        self.next_row_id += 1;

        let user_input = cx.new(|cx| {
            TextInput::new("ops", cx)
                .monospace(true)
                .with_value(host.user.unwrap_or_default())
        });
        let host_input = cx.new(|cx| {
            TextInput::new("worker-01.prod.internal", cx)
                .monospace(true)
                .intercept_paste(true)
                .with_value(host.host)
        });
        let port_input = cx.new(|cx| {
            TextInput::new("22", cx)
                .monospace(true)
                .with_value(host.port.to_string())
        });

        let mut row_subs = Vec::new();
        row_subs.push(cx.subscribe(&user_input, |this, _, event, cx| {
            if matches!(event, TextInputEvent::Changed(_)) {
                this.validation_error = None;
                cx.notify();
            }
        }));
        row_subs.push(cx.subscribe(&port_input, |this, _, event, cx| {
            if matches!(event, TextInputEvent::Changed(_)) {
                this.validation_error = None;
                cx.notify();
            }
        }));
        row_subs.push(
            cx.subscribe(&host_input, move |this, entity, event, cx| match event {
                TextInputEvent::Changed(_) => {
                    this.validation_error = None;
                    cx.notify();
                }
                TextInputEvent::Pasted(raw) => {
                    if let Some(parsed) = parse_ssh_host_paste(raw) {
                        if let Some(row) = this.host_rows.iter().find(|r| r.id == row_id) {
                            if let Some(u) = parsed.user {
                                row.user.update(cx, |i, cx| i.set_value(u, cx));
                            }
                            row.host.update(cx, |i, cx| i.set_value(parsed.host, cx));
                            row.port
                                .update(cx, |i, cx| i.set_value(parsed.port.to_string(), cx));
                        }
                    } else {
                        entity.update(cx, |i, cx| {
                            i.insert_text(raw, cx);
                        });
                    }
                    this.validation_error = None;
                    cx.notify();
                }
                TextInputEvent::Submitted => {}
            }),
        );

        self.host_rows.push(HostRowInputs {
            id: row_id,
            user: user_input,
            host: host_input,
            port: port_input,
            _subscriptions: row_subs,
        });
    }

    fn remove_host_row(&mut self, row_id: usize, cx: &mut Context<Self>) {
        if self.host_rows.len() <= 1 {
            return;
        }
        self.host_rows.retain(|r| r.id != row_id);
        cx.notify();
    }

    fn push_aws_command_row(&mut self, step: AwsCommandStep, cx: &mut Context<Self>) {
        let row_id = self.next_row_id;
        self.next_row_id += 1;

        let label_input = cx.new(|cx| {
            TextInput::new("label (opt)", cx)
                .monospace(true)
                .with_value(step.label.unwrap_or_default())
        });
        let command_input = cx.new(|cx| {
            TextInput::new("aws ssm start-session --target i-...", cx)
                .monospace(true)
                .with_value(step.command)
        });

        let mut row_subs = Vec::new();
        for field in [&label_input, &command_input] {
            row_subs.push(cx.subscribe(field, |this, _, event, cx| {
                if matches!(event, TextInputEvent::Changed(_)) {
                    this.validation_error = None;
                    cx.notify();
                }
            }));
        }

        self.aws_command_rows.push(AwsCommandRowInputs {
            id: row_id,
            label: label_input,
            command: command_input,
            _subscriptions: row_subs,
        });
    }

    fn remove_aws_command_row(&mut self, row_id: usize, cx: &mut Context<Self>) {
        if self.aws_command_rows.len() <= 1 {
            return;
        }
        self.aws_command_rows.retain(|r| r.id != row_id);
        cx.notify();
    }

    fn move_aws_command_row(&mut self, row_id: usize, delta: isize, cx: &mut Context<Self>) {
        let Some(pos) = self.aws_command_rows.iter().position(|r| r.id == row_id) else {
            return;
        };
        let target = pos as isize + delta;
        if target < 0 || (target as usize) >= self.aws_command_rows.len() {
            return;
        }
        self.aws_command_rows.swap(pos, target as usize);
        cx.notify();
    }

    fn collect_command_config(&self, cx: &gpui::App) -> CommandConfig {
        let mut env = BTreeMap::new();
        for line in self.environment.read(cx).value().lines() {
            let trimmed = line.trim();
            if let Some((k, v)) = trimmed.split_once('=') {
                let k = k.trim();
                if !k.is_empty() {
                    env.insert(k.to_string(), v.trim().to_string());
                }
            }
        }
        let dir = self.working_dir.read(cx).value().trim().to_string();
        CommandConfig {
            command: self.command.read(cx).value().trim().to_string(),
            working_dir: if dir.is_empty() { None } else { Some(dir) },
            env,
            restart_on_exit: self.restart_on_exit,
        }
    }

    fn collect_ssh_config(&self, cx: &gpui::App) -> SshConfig {
        let hosts: Vec<SshHost> = self
            .host_rows
            .iter()
            .map(|row| {
                let u = row.user.read(cx).value().trim().to_string();
                let h = row.host.read(cx).value().trim().to_string();
                let p = row
                    .port
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<u16>()
                    .ok()
                    .filter(|&p| p > 0)
                    .unwrap_or_else(default_ssh_port);
                SshHost::new(if u.is_empty() { None } else { Some(u) }, h, p)
            })
            .collect();

        let id_file = self.identity_file.read(cx).value().trim().to_string();
        SshConfig {
            hosts,
            identity_file: if id_file.is_empty() {
                None
            } else {
                Some(id_file)
            },
            extra_options: self.extra_options.read(cx).value().trim().to_string(),
            default_layout: self.default_layout,
            broadcast_on_start: self.broadcast_on_start,
        }
    }

    fn collect_aws_config(&self, cx: &gpui::App) -> AwsSessionConfig {
        let profile = self.aws_profile.read(cx).value().trim().to_string();
        let region = self.aws_region.read(cx).value().trim().to_string();
        let dir = self.aws_working_dir.read(cx).value().trim().to_string();
        let setup_commands: Vec<String> = self
            .aws_setup_commands
            .read(cx)
            .value()
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let commands: Vec<AwsCommandStep> = self
            .aws_command_rows
            .iter()
            .map(|row| {
                let label = row.label.read(cx).value().trim().to_string();
                let cmd = row.command.read(cx).value().trim().to_string();
                AwsCommandStep::new(if label.is_empty() { None } else { Some(label) }, cmd)
            })
            .collect();

        AwsSessionConfig {
            profile: if profile.is_empty() {
                None
            } else {
                Some(profile)
            },
            region: if region.is_empty() {
                None
            } else {
                Some(region)
            },
            working_dir: if dir.is_empty() { None } else { Some(dir) },
            env: self.aws_env.clone(),
            setup_commands,
            commands,
            execution_mode: self.aws_execution_mode,
            default_layout: self.aws_default_layout,
            broadcast_on_start: self.aws_broadcast_on_start,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.validation_error = Some("Name is required.".to_string());
            cx.notify();
            return;
        }

        let kind = match self.entry_type {
            EntryTypeTab::Command => {
                let cfg = self.collect_command_config(cx);
                if cfg.command.is_empty() {
                    self.validation_error = Some("Command is required.".to_string());
                    cx.notify();
                    return;
                }
                EntryKind::Command(cfg)
            }
            EntryTypeTab::Ssh => {
                let mut cfg = self.collect_ssh_config(cx);
                cfg.hosts.retain(|h| !h.host.is_empty());
                if cfg.hosts.is_empty() {
                    self.validation_error = Some("At least one SSH host is required.".to_string());
                    cx.notify();
                    return;
                }
                if let Some(bad) = cfg.hosts.iter().find(|h| h.host.starts_with('-')) {
                    self.validation_error =
                        Some(format!("Host '{}' cannot start with '-'.", bad.host));
                    cx.notify();
                    return;
                }
                EntryKind::Ssh(cfg)
            }
            EntryTypeTab::AwsSession => {
                let mut cfg = self.collect_aws_config(cx);
                if let Some(profile) = cfg.profile.as_deref()
                    && let Err(err) = validate_aws_profile(profile)
                {
                    self.validation_error = Some(err.to_string());
                    cx.notify();
                    return;
                }
                if let Some(region) = cfg.region.as_deref()
                    && let Err(err) = validate_aws_region(region)
                {
                    self.validation_error = Some(err.to_string());
                    cx.notify();
                    return;
                }
                cfg.commands.retain(|s| !s.command.is_empty());
                if cfg.commands.is_empty() {
                    self.validation_error =
                        Some("At least one AWS command is required.".to_string());
                    cx.notify();
                    return;
                }
                EntryKind::AwsSession(cfg)
            }
        };

        let id = self.editing_id.clone().unwrap_or_else(|| {
            let prefix = match self.entry_type {
                EntryTypeTab::Command => "cmd",
                EntryTypeTab::Ssh => "ssh",
                EntryTypeTab::AwsSession => "aws",
            };
            generate_entry_id(prefix)
        });

        cx.emit(EntryModalEvent::Saved(Box::new(Entry {
            id,
            name,
            kind,
            folder_id: self.folder_id.clone(),
            last_run_epoch_secs: self.last_run_epoch_secs,
        })));
    }

    pub fn render_with_theme(
        &mut self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.needs_initial_focus {
            self.needs_initial_focus = false;
            self.name
                .update(cx, |input, cx| input.focus_and_reveal(window, cx));
        }
        let title = match &self.original_name {
            Some(name) => format!("Edit \"{name}\""),
            None => "New entry".to_string(),
        };

        let name_el = self.name.update(cx, |i, cx| {
            i.render_with_theme(theme, window, cx).into_any_element()
        });

        let body_fields = match self.entry_type {
            EntryTypeTab::Command => self.render_command_fields(theme, window, cx),
            EntryTypeTab::Ssh => self.render_ssh_fields(theme, window, cx),
            EntryTypeTab::AwsSession => self.render_aws_fields(theme, window, cx),
        };

        let runs_lines: Vec<String> = match self.entry_type {
            EntryTypeTab::Command => {
                let preview = format_command_preview(&self.collect_command_config(cx));
                if preview.is_empty() {
                    vec!["(enter a command)".to_string()]
                } else {
                    vec![preview]
                }
            }
            EntryTypeTab::Ssh => {
                let ssh = self.collect_ssh_config(cx);
                let lines: Vec<String> = ssh
                    .hosts
                    .iter()
                    .filter(|h| !h.host.is_empty())
                    .map(|h| format_ssh_preview(&ssh, h))
                    .collect();
                if lines.is_empty() {
                    vec!["ssh user@host".to_string()]
                } else {
                    lines
                }
            }
            EntryTypeTab::AwsSession => {
                let aws = self.collect_aws_config(cx);
                let lines = format_aws_preview(&aws);
                if lines.is_empty() {
                    vec!["(enter an AWS command)".to_string()]
                } else {
                    lines
                }
            }
        };

        let is_edit = self.editing_id.is_some();

        let footer_left = if is_edit {
            if self.confirming_delete {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.danger_red)
                            .child("Delete this entry?"),
                    )
                    .child(
                        div()
                            .id("modal-confirm-delete-btn")
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(theme.danger_red)
                            .text_color(gpui::rgb(0xFFFFFF))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    if let Some(id) = this.editing_id.clone() {
                                        cx.emit(EntryModalEvent::Deleted(id));
                                    }
                                }),
                            )
                            .child("Delete"),
                    )
                    .child(
                        div()
                            .id("modal-keep-entry-btn")
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .text_xs()
                            .text_color(theme.text_secondary)
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme.text_primary))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.confirming_delete = false;
                                    cx.notify();
                                }),
                            )
                            .child("Keep"),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("modal-delete-btn")
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .text_xs()
                            .text_color(theme.danger_red)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.danger_red_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.confirming_delete = true;
                                    cx.notify();
                                }),
                            )
                            .child("Delete"),
                    )
                    .child(
                        div()
                            .id("modal-duplicate-btn")
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .text_xs()
                            .text_color(theme.text_secondary)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.bg_surface_hover).text_color(theme.text_primary))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    if let Some(id) = this.editing_id.clone() {
                                        cx.emit(EntryModalEvent::Duplicated(id));
                                    }
                                }),
                            )
                            .child("⧉ Duplicate"),
                    )
                    .into_any_element()
            }
        } else {
            div().into_any_element()
        };

        let dragging_body_v = matches!(self.scrollbar_drag, Some(ModalScrollbarDrag::BodyV { .. }));
        let dragging_runs_v = matches!(self.scrollbar_drag, Some(ModalScrollbarDrag::RunsV { .. }));
        let dragging_runs_h = matches!(self.scrollbar_drag, Some(ModalScrollbarDrag::RunsH { .. }));

        div()
            .id("entry-modal-backdrop")
            .track_focus(&self.modal_focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.bg_modal_backdrop)
            .p(px(20.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    cx.emit(EntryModalEvent::Cancelled);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                let Some(drag) = this.scrollbar_drag else {
                    return;
                };
                if !event.dragging() {
                    this.scrollbar_drag = None;
                    cx.notify();
                    return;
                }
                match drag {
                    ModalScrollbarDrag::BodyV {
                        start_y,
                        start_offset,
                        max_offset,
                        travel_px,
                    } => {
                        let dy = f32::from(event.position.y) - start_y;
                        let ny = (start_offset + (dy / travel_px) * max_offset)
                            .clamp(0.0, max_offset);
                        this.body_scroll.set_offset(point(px(0.0), px(-ny)));
                        window.refresh();
                        cx.notify();
                    }
                    ModalScrollbarDrag::RunsV {
                        start_y,
                        start_offset,
                        max_offset,
                        travel_px,
                    } => {
                        let dy = f32::from(event.position.y) - start_y;
                        this.runs_scroll_y = (start_offset + (dy / travel_px) * max_offset)
                            .clamp(0.0, max_offset);
                        cx.notify();
                    }
                    ModalScrollbarDrag::RunsH {
                        start_x,
                        start_offset,
                        max_offset,
                        travel_px,
                    } => {
                        let dx = f32::from(event.position.x) - start_x;
                        this.runs_scroll_x = (start_offset + (dx / travel_px) * max_offset)
                            .clamp(0.0, max_offset);
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _event: &MouseUpEvent, _, cx| {
                    if this.scrollbar_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .id("entry-modal-card")
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(px(560.0))
                    .max_h(px(720.0))
                    .rounded(px(12.0))
                    .bg(theme.bg_modal)
                    .border_1()
                    .border_color(theme.border_strong)
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    // Modal header
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(20.0))
                            .py(px(14.0))
                            .border_b_1()
                            .border_color(theme.border_subtle)
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .id("modal-close-x")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded(px(6.0))
                                    .text_sm()
                                    .text_color(theme.text_muted)
                                    .cursor_pointer()
                                    .hover(|s| {
                                        s.bg(theme.bg_surface_hover).text_color(theme.text_primary)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(EntryModalEvent::Cancelled);
                                        }),
                                    )
                                    .child("×"),
                            ),
                    )
                    // Modal body with visible vertical scrollbar on overflow
                    .child({
                        let body_max_y = f32::from(self.body_scroll.max_offset().height);
                        let body_vh = f32::from(self.body_scroll.bounds().size.height);
                        let show_body_v = body_max_y > 0.5 && body_vh > 0.0;
                        let body_cur_y = (-f32::from(self.body_scroll.offset().y))
                            .clamp(0.0, body_max_y.max(0.0));

                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .w_full()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .id("modal-body-scroll")
                                    .track_scroll(&self.body_scroll)
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .w_full()
                                    .min_w(px(0.0))
                                    .min_h(px(0.0))
                                    .overflow_y_scroll()
                                    .pl(px(20.0))
                                    .pr(if show_body_v { px(26.0) } else { px(20.0) })
                                    .py(px(16.0))
                                    .gap(px(12.0))
                                    // Type segmented switch
                                    .child(field_group(
                                        "Type",
                                        theme,
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .p(px(3.0))
                                            .rounded(px(7.0))
                                            .bg(theme.bg_surface)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .child(
                                                div()
                                                    .id("modal-type-command")
                                                    .px(px(12.0))
                                                    .py(px(5.0))
                                                    .rounded(px(5.0))
                                                    .text_xs()
                                                    .cursor_pointer()
                                                    .when(
                                                        self.entry_type == EntryTypeTab::Command,
                                                        |el| {
                                                            el.bg(theme.bg_surface_active)
                                                                .text_color(theme.text_primary)
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                        },
                                                    )
                                                    .when(
                                                        self.entry_type != EntryTypeTab::Command,
                                                        |el| el.text_color(theme.text_secondary),
                                                    )
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.set_entry_type(
                                                                EntryTypeTab::Command,
                                                                cx,
                                                            );
                                                        }),
                                                    )
                                                    .child(">_ Command"),
                                            )
                                            .child(
                                                div()
                                                    .id("modal-type-ssh")
                                                    .px(px(12.0))
                                                    .py(px(5.0))
                                                    .rounded(px(5.0))
                                                    .text_xs()
                                                    .cursor_pointer()
                                                    .when(
                                                        self.entry_type == EntryTypeTab::Ssh,
                                                        |el| {
                                                            el.bg(theme.bg_surface_active)
                                                                .text_color(theme.text_primary)
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                        },
                                                    )
                                                    .when(
                                                        self.entry_type != EntryTypeTab::Ssh,
                                                        |el| el.text_color(theme.text_secondary),
                                                    )
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.set_entry_type(
                                                                EntryTypeTab::Ssh,
                                                                cx,
                                                            );
                                                        }),
                                                    )
                                                    .child("▤ SSH"),
                                            )
                                            .child(
                                                div()
                                                    .id("modal-type-aws")
                                                    .px(px(12.0))
                                                    .py(px(5.0))
                                                    .rounded(px(5.0))
                                                    .text_xs()
                                                    .cursor_pointer()
                                                    .when(
                                                        self.entry_type == EntryTypeTab::AwsSession,
                                                        |el| {
                                                            el.bg(theme.bg_surface_active)
                                                                .text_color(theme.text_primary)
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                        },
                                                    )
                                                    .when(
                                                        self.entry_type != EntryTypeTab::AwsSession,
                                                        |el| el.text_color(theme.text_secondary),
                                                    )
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.set_entry_type(
                                                                EntryTypeTab::AwsSession,
                                                                cx,
                                                            );
                                                        }),
                                                    )
                                                    .child("☁ AWS"),
                                            )
                                            .into_any_element(),
                                    ))
                                    // Name
                                    .child(field_group("Name", theme, name_el))
                                    // Folder picker (scoped to active category)
                                    .child(self.render_folder_picker(theme, window, cx))
                                    // Type-specific fields
                                    .child(body_fields)
                                    // RUNS preview box with deterministic horizontal & vertical scrollbars
                                    .child({
                                        let longest_chars = runs_lines
                                            .iter()
                                            .map(|l| l.chars().count())
                                            .max()
                                            .unwrap_or(0);
                                        let line_count = runs_lines.len().max(1);
                                        let content_w = (longest_chars as f32) * 7.6 + 8.0;
                                        let content_h = (line_count as f32) * 20.0;
                                        let vw = if show_body_v { 482.0 } else { 492.0 };
                                        let vh = 104.0f32;
                                        let max_x = (content_w - vw).max(0.0);
                                        let max_y = (content_h - vh).max(0.0);
                                        let show_h = max_x > 1.0;
                                        let show_v = max_y > 1.0;
                                        self.runs_scroll_x = self.runs_scroll_x.clamp(0.0, max_x);
                                        self.runs_scroll_y = self.runs_scroll_y.clamp(0.0, max_y);
                                        let cur_x = self.runs_scroll_x;
                                        let cur_y = self.runs_scroll_y;

                                        div()
                                            .flex()
                                            .flex_col()
                                            .w_full()
                                            .min_w(px(0.0))
                                            .gap(px(6.0))
                                            .p(px(12.0))
                                            .rounded(px(8.0))
                                            .bg(theme.bg_terminal)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.text_muted)
                                                    .child("RUNS"),
                                            )
                                            .child(
                                                div()
                                                    .id("modal-runs-viewport")
                                                    .relative()
                                                    .w_full()
                                                    .min_w(px(0.0))
                                                    .max_h(px(if show_h { 116.0 } else { 104.0 }))
                                                    .overflow_hidden()
                                                    .pr(if show_v { px(12.0) } else { px(0.0) })
                                                    .pb(if show_h { px(14.0) } else { px(0.0) })
                                                    .on_scroll_wheel(cx.listener(
                                                        move |this,
                                                              event: &ScrollWheelEvent,
                                                              _,
                                                              cx| {
                                                            let (dx, dy) = match event.delta {
                                                                ScrollDelta::Lines(pt) => (
                                                                    -pt.x * 24.0,
                                                                    -pt.y * 20.0,
                                                                ),
                                                                ScrollDelta::Pixels(pt) => (
                                                                    -f32::from(pt.x),
                                                                    -f32::from(pt.y),
                                                                ),
                                                            };
                                                            let eff_dx = if dx.abs() < 0.01
                                                                && (event.modifiers.shift
                                                                    || !show_v)
                                                            {
                                                                dy
                                                            } else {
                                                                dx
                                                            };
                                                            let nx = (this.runs_scroll_x + eff_dx)
                                                                .clamp(0.0, max_x);
                                                            let ny = if show_v {
                                                                (this.runs_scroll_y + dy)
                                                                    .clamp(0.0, max_y)
                                                            } else {
                                                                0.0
                                                            };
                                                            if (nx - this.runs_scroll_x).abs()
                                                                > 0.1
                                                                || (ny - this.runs_scroll_y).abs()
                                                                    > 0.1
                                                            {
                                                                this.runs_scroll_x = nx;
                                                                this.runs_scroll_y = ny;
                                                                cx.stop_propagation();
                                                                cx.notify();
                                                            }
                                                        },
                                                    ))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(4.0))
                                                            .ml(px(-cur_x))
                                                            .mt(px(-cur_y))
                                                            .children(
                                                                runs_lines.into_iter().map(
                                                                    |line| {
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .text_xs()
                                                                            .line_height(px(16.0))
                                                                            .font_family("Menlo")
                                                                            .text_color(
                                                                                theme.text_primary,
                                                                            )
                                                                            .whitespace_nowrap()
                                                                            .child(line)
                                                                    },
                                                                ),
                                                            ),
                                                    )
                                                    .when(show_v, |el| {
                                                        let total_h = (vh + max_y).max(1.0);
                                                        let thumb_f =
                                                            (vh / total_h).clamp(0.18, 1.0);
                                                        let rem_f = (1.0 - thumb_f).max(0.0);
                                                        let top_f = (cur_y / max_y) * rem_f;
                                                        let bot_f = (rem_f - top_f).max(0.0);
                                                        let page_y = (vh * 0.8).max(24.0);
                                                        let travel_px = (vh * rem_f).max(1.0);
                                                        el.child(
                                                            div()
                                                                .id("modal-runs-sb-v")
                                                                .absolute()
                                                                .top(px(0.0))
                                                                .bottom(if show_h {
                                                                    px(12.0)
                                                                } else {
                                                                    px(0.0)
                                                                })
                                                                .right(px(0.0))
                                                                .w(px(7.0))
                                                                .flex()
                                                                .flex_col()
                                                                .items_center()
                                                                .rounded(px(999.0))
                                                                .bg(theme.bg_pane_header)
                                                                .child(
                                                                    div()
                                                                        .id("modal-runs-sb-v-up")
                                                                        .w_full()
                                                                        .h(gpui::relative(top_f))
                                                                        .cursor_pointer()
                                                                        .on_mouse_down(
                                                                            MouseButton::Left,
                                                                            cx.listener(
                                                                                move |this, _, _, cx| {
                                                                                    this.runs_scroll_y =
                                                                                        (this.runs_scroll_y
                                                                                            - page_y)
                                                                                            .max(0.0);
                                                                                    cx.notify();
                                                                                },
                                                                            ),
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .id("modal-runs-sb-v-thumb")
                                                                        .w(px(5.0))
                                                                        .h(gpui::relative(thumb_f))
                                                                        .rounded(px(999.0))
                                                                        .cursor_pointer()
                                                                        .bg(if dragging_runs_v {
                                                                            theme.text_primary
                                                                        } else {
                                                                            theme.text_muted
                                                                        })
                                                                        .hover(|s| {
                                                                            s.bg(theme.text_primary)
                                                                        })
                                                                        .on_mouse_down(
                                                                            MouseButton::Left,
                                                                            cx.listener(
                                                                                move |this, event: &MouseDownEvent, _, cx| {
                                                                                    cx.stop_propagation();
                                                                                    this.scrollbar_drag = Some(ModalScrollbarDrag::RunsV {
                                                                                        start_y: f32::from(event.position.y),
                                                                                        start_offset: cur_y,
                                                                                        max_offset: max_y,
                                                                                        travel_px,
                                                                                    });
                                                                                    cx.notify();
                                                                                },
                                                                            ),
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .id("modal-runs-sb-v-dn")
                                                                        .w_full()
                                                                        .h(gpui::relative(bot_f))
                                                                        .cursor_pointer()
                                                                        .on_mouse_down(
                                                                            MouseButton::Left,
                                                                            cx.listener(
                                                                                move |this, _, _, cx| {
                                                                                    this.runs_scroll_y =
                                                                                        (this.runs_scroll_y
                                                                                            + page_y)
                                                                                            .min(max_y);
                                                                                    cx.notify();
                                                                                },
                                                                            ),
                                                                        ),
                                                                ),
                                                        )
                                                    })
                                                    .when(show_h, |el| {
                                                        let total_w = (vw + max_x).max(1.0);
                                                        let thumb_f =
                                                            (vw / total_w).clamp(0.14, 1.0);
                                                        let rem_f = (1.0 - thumb_f).max(0.0);
                                                        let left_f = (cur_x / max_x) * rem_f;
                                                        let right_f = (rem_f - left_f).max(0.0);
                                                        let page_x = (vw * 0.65).max(60.0);
                                                        let track_w = if show_v { vw - 12.0 } else { vw };
                                                        let travel_px = (track_w * rem_f).max(1.0);
                                                        el.child(
                                                            div()
                                                                .id("modal-runs-sb-h")
                                                                .absolute()
                                                                .left(px(0.0))
                                                                .right(if show_v {
                                                                    px(12.0)
                                                                } else {
                                                                    px(0.0)
                                                                })
                                                                .bottom(px(0.0))
                                                                .h(px(8.0))
                                                                .flex()
                                                                .items_center()
                                                                .rounded(px(999.0))
                                                                .bg(theme.bg_pane_header)
                                                                .child(
                                                                    div()
                                                                        .id("modal-runs-sb-h-left")
                                                                        .h_full()
                                                                        .w(gpui::relative(left_f))
                                                                        .cursor_pointer()
                                                                        .on_mouse_down(
                                                                            MouseButton::Left,
                                                                            cx.listener(
                                                                                move |this, _, _, cx| {
                                                                                    this.runs_scroll_x =
                                                                                        (this.runs_scroll_x
                                                                                            - page_x)
                                                                                            .max(0.0);
                                                                                    cx.notify();
                                                                                },
                                                                            ),
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .id("modal-runs-sb-h-thumb")
                                                                        .h(px(5.0))
                                                                        .w(gpui::relative(thumb_f))
                                                                        .rounded(px(999.0))
                                                                        .cursor_pointer()
                                                                        .bg(if dragging_runs_h {
                                                                            theme.text_primary
                                                                        } else {
                                                                            theme.text_muted
                                                                        })
                                                                        .hover(|s| {
                                                                            s.bg(theme.text_primary)
                                                                        })
                                                                        .on_mouse_down(
                                                                            MouseButton::Left,
                                                                            cx.listener(
                                                                                move |this, event: &MouseDownEvent, _, cx| {
                                                                                    cx.stop_propagation();
                                                                                    this.scrollbar_drag = Some(ModalScrollbarDrag::RunsH {
                                                                                        start_x: f32::from(event.position.x),
                                                                                        start_offset: cur_x,
                                                                                        max_offset: max_x,
                                                                                        travel_px,
                                                                                    });
                                                                                    cx.notify();
                                                                                },
                                                                            ),
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .id("modal-runs-sb-h-right")
                                                                        .h_full()
                                                                        .w(gpui::relative(right_f))
                                                                        .cursor_pointer()
                                                                        .on_mouse_down(
                                                                            MouseButton::Left,
                                                                            cx.listener(
                                                                                move |this, _, _, cx| {
                                                                                    this.runs_scroll_x =
                                                                                        (this.runs_scroll_x
                                                                                            + page_x)
                                                                                            .min(max_x);
                                                                                    cx.notify();
                                                                                },
                                                                            ),
                                                                        ),
                                                                ),
                                                        )
                                                    }),
                                            )
                                    })
                                    .when_some(self.validation_error.clone(), |el, err| {
                                        el.child(
                                            div().text_xs().text_color(theme.danger_red).child(err),
                                        )
                                    }),
                            )
                            .when(show_body_v, |el| {
                                let total_h = (body_vh + body_max_y).max(1.0);
                                let thumb_f = (body_vh / total_h).clamp(0.12, 1.0);
                                let rem_f = (1.0 - thumb_f).max(0.0);
                                let top_f = (body_cur_y / body_max_y) * rem_f;
                                let bot_f = (rem_f - top_f).max(0.0);
                                let page_y = (body_vh * 0.8).max(60.0);
                                let track_h = (body_vh - 12.0).max(1.0);
                                let travel_px = (track_h * rem_f).max(1.0);
                                let sh_up = self.body_scroll.clone();
                                let sh_dn = self.body_scroll.clone();

                                el.child(
                                    div()
                                        .id("modal-body-sb-v")
                                        .absolute()
                                        .top(px(6.0))
                                        .bottom(px(6.0))
                                        .right(px(5.0))
                                        .w(px(7.0))
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .rounded(px(999.0))
                                        .bg(theme.bg_pane_header)
                                        .child(
                                            div()
                                                .id("modal-body-sb-v-up")
                                                .w_full()
                                                .h(gpui::relative(top_f))
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    move |_, window, _| {
                                                        let ny = (body_cur_y - page_y).max(0.0);
                                                        sh_up.set_offset(point(px(0.0), px(-ny)));
                                                        window.refresh();
                                                    },
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("modal-body-sb-v-thumb")
                                                .w(px(5.0))
                                                .h(gpui::relative(thumb_f))
                                                .rounded(px(999.0))
                                                .cursor_pointer()
                                                .bg(if dragging_body_v {
                                                    theme.text_primary
                                                } else {
                                                    theme.text_muted
                                                })
                                                .hover(|s| s.bg(theme.text_primary))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(
                                                        move |this, event: &MouseDownEvent, _, cx| {
                                                            cx.stop_propagation();
                                                            this.scrollbar_drag = Some(ModalScrollbarDrag::BodyV {
                                                                start_y: f32::from(event.position.y),
                                                                start_offset: body_cur_y,
                                                                max_offset: body_max_y,
                                                                travel_px,
                                                            });
                                                            cx.notify();
                                                        },
                                                    ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("modal-body-sb-v-dn")
                                                .w_full()
                                                .h(gpui::relative(bot_f))
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    move |_, window, _| {
                                                        let ny =
                                                            (body_cur_y + page_y).min(body_max_y);
                                                        sh_dn.set_offset(point(px(0.0), px(-ny)));
                                                        window.refresh();
                                                    },
                                                ),
                                        ),
                                )
                            })
                    })
                    // Modal footer
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(20.0))
                            .py(px(14.0))
                            .border_t_1()
                            .border_color(theme.border_subtle)
                            .child(footer_left)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id("modal-cancel-btn")
                                            .track_focus(&self.cancel_btn_focus)
                                            .px(px(14.0))
                                            .py(px(7.0))
                                            .rounded(px(6.0))
                                            .bg(theme.bg_surface)
                                            .border_1()
                                            .border_color(
                                                if self.cancel_btn_focus.is_focused(window) {
                                                    theme.accent_green_border
                                                } else {
                                                    theme.border_subtle
                                                },
                                            )
                                            .text_xs()
                                            .text_color(theme.text_primary)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(theme.bg_surface_hover))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|_, _, _, cx| {
                                                    cx.emit(EntryModalEvent::Cancelled);
                                                }),
                                            )
                                            .child("Cancel"),
                                    )
                                    .child(
                                        div()
                                            .id("modal-save-btn")
                                            .track_focus(&self.save_btn_focus)
                                            .px(px(14.0))
                                            .py(px(7.0))
                                            .rounded(px(6.0))
                                            .bg(theme.accent_green)
                                            .border_1()
                                            .border_color(
                                                if self.save_btn_focus.is_focused(window) {
                                                    theme.text_primary
                                                } else {
                                                    theme.accent_green
                                                },
                                            )
                                            .text_color(theme.text_on_accent)
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .cursor_pointer()
                                            .hover(|s| s.opacity(0.9))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    this.submit(cx);
                                                }),
                                            )
                                            .child(if is_edit {
                                                "Save changes"
                                            } else {
                                                "Add entry"
                                            }),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_folder_picker(
        &mut self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_cat = self.active_category();
        let cat_folders: Vec<(FolderId, String)> = self
            .available_folders
            .iter()
            .filter(|f| f.category == active_cat)
            .map(|f| (f.id.clone(), f.name.clone()))
            .collect();

        let mut pills = div().flex().flex_wrap().items_center().gap(px(6.0)).child(
            div()
                .id("modal-folder-none")
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .border_1()
                .text_xs()
                .cursor_pointer()
                .when(self.folder_id.is_none(), |el| {
                    el.bg(theme.bg_surface_active)
                        .border_color(theme.border_strong)
                        .text_color(theme.text_primary)
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(self.folder_id.is_some(), |el| {
                    el.bg(theme.bg_surface)
                        .border_color(theme.border_subtle)
                        .text_color(theme.text_secondary)
                        .hover(|s| s.bg(theme.bg_surface_hover))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.folder_id = None;
                        cx.notify();
                    }),
                )
                .child("None"),
        );

        for (fid, fname) in cat_folders {
            let selected = self.folder_id.as_deref() == Some(fid.as_str());
            let fid_click = fid.clone();
            pills = pills.child(
                div()
                    .id(SharedString::from(format!("modal-folder-{fid}")))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .border_1()
                    .text_xs()
                    .cursor_pointer()
                    .when(selected, |el| {
                        el.bg(theme.bg_surface_active)
                            .border_color(theme.border_strong)
                            .text_color(theme.text_primary)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!selected, |el| {
                        el.bg(theme.bg_surface)
                            .border_color(theme.border_subtle)
                            .text_color(theme.text_secondary)
                            .hover(|s| s.bg(theme.bg_surface_hover))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.folder_id = Some(fid_click.clone());
                            cx.notify();
                        }),
                    )
                    .child(format!("◫ {fname}")),
            );
        }

        pills = pills.child(
            div()
                .id("modal-folder-new-btn")
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(theme.border_subtle)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.accent_green)
                .cursor_pointer()
                .hover(|s| s.bg(theme.bg_surface_hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.creating_folder = true;
                        let handle = this.new_folder_name.read(cx).focus_handle(cx);
                        window.focus(&handle);
                        cx.notify();
                    }),
                )
                .child("+ New folder"),
        );

        let mut body = div().flex().flex_col().gap(px(6.0)).child(pills);
        if self.creating_folder {
            let input_el = self.new_folder_name.update(cx, |i, cx| {
                i.render_with_theme(theme, window, cx).into_any_element()
            });
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_1().min_w(px(0.0)).child(input_el))
                    .child(
                        div()
                            .id("modal-inline-folder-add")
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(theme.accent_green)
                            .text_color(theme.text_on_accent)
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.confirm_inline_new_folder(cx);
                                }),
                            )
                            .child("Add"),
                    )
                    .child(
                        div()
                            .id("modal-inline-folder-cancel")
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(theme.bg_surface)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .text_xs()
                            .text_color(theme.text_secondary)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.bg_surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.creating_folder = false;
                                    this.new_folder_name
                                        .update(cx, |i, cx| i.set_value(String::new(), cx));
                                    cx.notify();
                                }),
                            )
                            .child("Cancel"),
                    ),
            );
        }

        field_group("Folder", theme, body.into_any_element())
    }

    fn render_command_fields(
        &mut self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cmd_el = self.command.update(cx, |i, cx| {
            i.render_with_theme(theme, window, cx).into_any_element()
        });
        let dir_el = self.working_dir.update(cx, |i, cx| {
            i.render_with_theme(theme, window, cx).into_any_element()
        });
        let env_el = self.environment.update(cx, |i, cx| {
            i.render_with_theme(theme, window, cx).into_any_element()
        });

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(field_group("Command", theme, cmd_el))
            .child(field_group("Working directory", theme, dir_el))
            .child(field_group("Environment", theme, env_el))
            .child(render_checkbox(
                "modal-restart-checkbox",
                "Restart automatically when the process exits",
                self.restart_on_exit,
                &self.restart_checkbox_focus,
                self.restart_checkbox_focus.is_focused(window),
                theme,
                cx.listener(|this, _, _, cx| {
                    this.restart_on_exit = !this.restart_on_exit;
                    cx.notify();
                }),
            ))
            .into_any_element()
    }

    fn render_ssh_fields(
        &mut self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let multi_host = self.host_rows.len() > 1;
        let can_remove = self.host_rows.len() > 1;

        let mut rows_col = div().flex().flex_col().gap(px(6.0));
        let row_snapshots: Vec<_> = self
            .host_rows
            .iter()
            .map(|r| (r.id, r.user.clone(), r.host.clone(), r.port.clone()))
            .collect();

        for (row_id, user_ent, host_ent, port_ent) in row_snapshots {
            let user_el = user_ent.update(cx, |i, cx| {
                i.render_with_theme(theme, window, cx).into_any_element()
            });
            let host_el = host_ent.update(cx, |i, cx| {
                i.render_with_theme(theme, window, cx).into_any_element()
            });
            let port_el = port_ent.update(cx, |i, cx| {
                i.render_with_theme(theme, window, cx).into_any_element()
            });

            rows_col = rows_col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(110.0)).flex_shrink_0().child(user_el))
                    .child(div().text_xs().text_color(theme.text_muted).child("@"))
                    .child(div().flex_1().min_w(px(0.0)).child(host_el))
                    .child(div().text_xs().text_color(theme.text_muted).child(":"))
                    .child(div().w(px(64.0)).flex_shrink_0().child(port_el))
                    .child(
                        div()
                            .id(SharedString::from(format!("modal-remove-host-{row_id}")))
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(5.0))
                            .text_xs()
                            .text_color(if can_remove {
                                theme.text_muted
                            } else {
                                theme.border_subtle
                            })
                            .when(can_remove, |el| {
                                el.cursor_pointer()
                                    .hover(|s| {
                                        s.bg(theme.bg_surface_hover).text_color(theme.text_primary)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.remove_host_row(row_id, cx);
                                        }),
                                    )
                            })
                            .child("×"),
                    ),
            );
        }

        let id_el = self.identity_file.update(cx, |i, cx| {
            i.render_with_theme(theme, window, cx).into_any_element()
        });
        let opts_el = self.extra_options.update(cx, |i, cx| {
            i.render_with_theme(theme, window, cx).into_any_element()
        });

        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                field_group(
                    "Hosts",
                    theme,
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(rows_col)
                        .child(
                            div()
                                .id("modal-add-host-btn")
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.accent_green)
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.85))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        let inherited_user = this
                                            .host_rows
                                            .last()
                                            .map(|r| r.user.read(cx).value().trim().to_string())
                                            .filter(|u| !u.is_empty());
                                        this.push_host_row(
                                            SshHost::new(inherited_user, "", default_ssh_port()),
                                            cx,
                                        );
                                        cx.notify();
                                    }),
                                )
                                .child("+ Add host"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.text_muted)
                                .child("Each host opens in its own terminal. Paste user@host:port into the host field to fill all three."),
                        )
                        .into_any_element(),
                ),
            )
            .child(field_group("Identity file", theme, id_el))
            .child(field_group("Extra ssh options", theme, opts_el));

        // Hide multi-host layout & broadcast controls when only 1 host is configured (see ui/13)
        if multi_host {
            col = col
                .child(field_group(
                    "Open hosts as",
                    theme,
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .p(px(3.0))
                        .rounded(px(7.0))
                        .bg(theme.bg_surface)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .child(
                            div()
                                .id("modal-layout-splits")
                                .px(px(12.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .text_xs()
                                .cursor_pointer()
                                .when(self.default_layout == MultiHostLayout::Splits, |el| {
                                    el.bg(theme.bg_surface_active)
                                        .text_color(theme.text_primary)
                                        .font_weight(FontWeight::SEMIBOLD)
                                })
                                .when(self.default_layout != MultiHostLayout::Splits, |el| {
                                    el.text_color(theme.text_secondary)
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.default_layout = MultiHostLayout::Splits;
                                        cx.notify();
                                    }),
                                )
                                .child("Split panes"),
                        )
                        .child(
                            div()
                                .id("modal-layout-tabs")
                                .px(px(12.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .text_xs()
                                .cursor_pointer()
                                .when(self.default_layout == MultiHostLayout::Tabs, |el| {
                                    el.bg(theme.bg_surface_active)
                                        .text_color(theme.text_primary)
                                        .font_weight(FontWeight::SEMIBOLD)
                                })
                                .when(self.default_layout != MultiHostLayout::Tabs, |el| {
                                    el.text_color(theme.text_secondary)
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.default_layout = MultiHostLayout::Tabs;
                                        cx.notify();
                                    }),
                                )
                                .child("Tabs"),
                        )
                        .into_any_element(),
                ))
                .child(render_checkbox(
                    "modal-broadcast-checkbox",
                    "Send keystrokes to every host at once",
                    self.broadcast_on_start,
                    &self.ssh_broadcast_focus,
                    self.ssh_broadcast_focus.is_focused(window),
                    theme,
                    cx.listener(|this, _, _, cx| {
                        this.broadcast_on_start = !this.broadcast_on_start;
                        cx.notify();
                    }),
                ));
        }

        col.into_any_element()
    }

    fn render_aws_fields(
        &mut self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let profile_el = self.aws_profile.update(cx, |i, cx| {
            i.render_with_theme(theme, window, cx).into_any_element()
        });
        let region_el = self.aws_region.update(cx, |i, cx| {
            i.render_with_theme(theme, window, cx).into_any_element()
        });
        let dir_el = self.aws_working_dir.update(cx, |i, cx| {
            i.render_with_theme(theme, window, cx).into_any_element()
        });
        let setup_el = self.aws_setup_commands.update(cx, |i, cx| {
            i.render_with_theme(theme, window, cx).into_any_element()
        });

        let row_count = self.aws_command_rows.len();
        let can_remove = row_count > 1;
        let show_multi_pane =
            self.aws_execution_mode == AwsExecutionMode::Parallel && row_count > 1;

        let mut rows_col = div().flex().flex_col().gap(px(6.0));
        let row_snapshots: Vec<_> = self
            .aws_command_rows
            .iter()
            .enumerate()
            .map(|(idx, r)| (idx, r.id, r.label.clone(), r.command.clone()))
            .collect();

        for (idx, row_id, label_ent, cmd_ent) in row_snapshots {
            let label_el = label_ent.update(cx, |i, cx| {
                i.render_with_theme(theme, window, cx).into_any_element()
            });
            let cmd_el = cmd_ent.update(cx, |i, cx| {
                i.render_with_theme(theme, window, cx).into_any_element()
            });
            let can_up = idx > 0;
            let can_down = idx + 1 < row_count;

            rows_col = rows_col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(108.0)).flex_shrink_0().child(label_el))
                    .child(div().flex_1().min_w(px(0.0)).child(cmd_el))
                    .when(row_count > 1, |el| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("modal-aws-up-{row_id}")))
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(20.0))
                                .h(px(24.0))
                                .rounded(px(4.0))
                                .text_xs()
                                .text_color(if can_up {
                                    theme.text_muted
                                } else {
                                    theme.border_subtle
                                })
                                .when(can_up, |btn| {
                                    btn.cursor_pointer()
                                        .hover(|s| {
                                            s.bg(theme.bg_surface_hover)
                                                .text_color(theme.text_primary)
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.move_aws_command_row(row_id, -1, cx);
                                            }),
                                        )
                                })
                                .child("↑"),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("modal-aws-down-{row_id}")))
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(20.0))
                                .h(px(24.0))
                                .rounded(px(4.0))
                                .text_xs()
                                .text_color(if can_down {
                                    theme.text_muted
                                } else {
                                    theme.border_subtle
                                })
                                .when(can_down, |btn| {
                                    btn.cursor_pointer()
                                        .hover(|s| {
                                            s.bg(theme.bg_surface_hover)
                                                .text_color(theme.text_primary)
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.move_aws_command_row(row_id, 1, cx);
                                            }),
                                        )
                                })
                                .child("↓"),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("modal-remove-aws-cmd-{row_id}")))
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(5.0))
                            .text_xs()
                            .text_color(if can_remove {
                                theme.text_muted
                            } else {
                                theme.border_subtle
                            })
                            .when(can_remove, |el| {
                                el.cursor_pointer()
                                    .hover(|s| {
                                        s.bg(theme.bg_surface_hover).text_color(theme.text_primary)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.remove_aws_command_row(row_id, cx);
                                        }),
                                    )
                            })
                            .child("×"),
                    ),
            );
        }

        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            // Profile & Region side by side
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(field_group("AWS Profile", theme, profile_el)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(field_group("Region", theme, region_el)),
                    ),
            )
            .child(field_group("Working directory (optional)", theme, dir_el))
            // Execution mode switch
            .child(field_group(
                "Execution mode",
                theme,
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .p(px(3.0))
                    .rounded(px(7.0))
                    .bg(theme.bg_surface)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .child(
                        div()
                            .id("modal-aws-mode-seq")
                            .px(px(12.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .text_xs()
                            .cursor_pointer()
                            .when(self.aws_execution_mode == AwsExecutionMode::Sequential, |el| {
                                el.bg(theme.bg_surface_active)
                                    .text_color(theme.text_primary)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(self.aws_execution_mode != AwsExecutionMode::Sequential, |el| {
                                el.text_color(theme.text_secondary)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.aws_execution_mode = AwsExecutionMode::Sequential;
                                    cx.notify();
                                }),
                            )
                            .child("Sequential (1 terminal)"),
                    )
                    .child(
                        div()
                            .id("modal-aws-mode-par")
                            .px(px(12.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .text_xs()
                            .cursor_pointer()
                            .when(self.aws_execution_mode == AwsExecutionMode::Parallel, |el| {
                                el.bg(theme.bg_surface_active)
                                    .text_color(theme.text_primary)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(self.aws_execution_mode != AwsExecutionMode::Parallel, |el| {
                                el.text_color(theme.text_secondary)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.aws_execution_mode = AwsExecutionMode::Parallel;
                                    cx.notify();
                                }),
                            )
                            .child("Parallel panes"),
                    )
                    .into_any_element(),
            ))
            // Optional pre-flight setup commands (one per line)
            .child(field_group(
                "Pre-flight setup commands (optional, one per line)",
                theme,
                setup_el,
            ))
            // Dynamic session commands
            .child(field_group(
                "Commands",
                theme,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(rows_col)
                    .child(
                        div()
                            .id("modal-add-aws-cmd-btn")
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.accent_green)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.85))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.push_aws_command_row(AwsCommandStep::new(None, ""), cx);
                                    cx.notify();
                                }),
                            )
                            .child("+ Add command"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.text_muted)
                            .child(match self.aws_execution_mode {
                                AwsExecutionMode::Sequential => {
                                    "Commands run in order in one terminal (stops on first error) with AWS_PROFILE and AWS_REGION set."
                                }
                                AwsExecutionMode::Parallel => {
                                    "Pre-flight setup runs first; once it succeeds, each command opens in its own terminal pane."
                                }
                            }),
                    )
                    .into_any_element(),
            ));

        if show_multi_pane {
            col = col
                .child(field_group(
                    "Open panes as",
                    theme,
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .p(px(3.0))
                        .rounded(px(7.0))
                        .bg(theme.bg_surface)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .child(
                            div()
                                .id("modal-aws-layout-splits")
                                .px(px(12.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .text_xs()
                                .cursor_pointer()
                                .when(self.aws_default_layout == MultiHostLayout::Splits, |el| {
                                    el.bg(theme.bg_surface_active)
                                        .text_color(theme.text_primary)
                                        .font_weight(FontWeight::SEMIBOLD)
                                })
                                .when(self.aws_default_layout != MultiHostLayout::Splits, |el| {
                                    el.text_color(theme.text_secondary)
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.aws_default_layout = MultiHostLayout::Splits;
                                        cx.notify();
                                    }),
                                )
                                .child("Split panes"),
                        )
                        .child(
                            div()
                                .id("modal-aws-layout-tabs")
                                .px(px(12.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .text_xs()
                                .cursor_pointer()
                                .when(self.aws_default_layout == MultiHostLayout::Tabs, |el| {
                                    el.bg(theme.bg_surface_active)
                                        .text_color(theme.text_primary)
                                        .font_weight(FontWeight::SEMIBOLD)
                                })
                                .when(self.aws_default_layout != MultiHostLayout::Tabs, |el| {
                                    el.text_color(theme.text_secondary)
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.aws_default_layout = MultiHostLayout::Tabs;
                                        cx.notify();
                                    }),
                                )
                                .child("Tabs"),
                        )
                        .into_any_element(),
                ))
                .child(render_checkbox(
                    "modal-aws-broadcast-checkbox",
                    "Send keystrokes to every pane at once",
                    self.aws_broadcast_on_start,
                    &self.aws_broadcast_focus,
                    self.aws_broadcast_focus.is_focused(window),
                    theme,
                    cx.listener(|this, _, _, cx| {
                        this.aws_broadcast_on_start = !this.aws_broadcast_on_start;
                        cx.notify();
                    }),
                ));
        }

        col.into_any_element()
    }
}

fn field_group(label: &'static str, theme: Theme, child: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w(px(0.0))
        .gap(px(5.0))
        .child(
            div()
                .text_xs()
                .text_color(theme.text_secondary)
                .child(label),
        )
        .child(child)
        .into_any_element()
}

fn render_checkbox(
    id: &'static str,
    label: &'static str,
    checked: bool,
    focus_handle: &FocusHandle,
    is_focused: bool,
    theme: Theme,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .track_focus(focus_handle)
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(4.0))
        .py(px(2.0))
        .mx(px(-4.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(if is_focused {
            theme.accent_green_border
        } else {
            gpui::rgba(0x00000000)
        })
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, on_click)
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(4.0))
                .border_1()
                .when(checked, |el| {
                    el.bg(theme.accent_green)
                        .border_color(theme.accent_green)
                        .text_color(theme.text_on_accent)
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .child("✓")
                })
                .when(!checked, |el| {
                    el.bg(theme.bg_input).border_color(if is_focused {
                        theme.accent_green_border
                    } else {
                        theme.border_strong
                    })
                }),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_primary)
                .child(label),
        )
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabSlot {
    Name,
    InlineNewFolder,
    Command,
    WorkingDir,
    Environment,
    RestartCheckbox,
    SshUser(usize),
    SshHost(usize),
    SshPort(usize),
    SshIdentityFile,
    SshExtraOptions,
    SshBroadcastCheckbox,
    AwsProfile,
    AwsRegion,
    AwsWorkingDir,
    AwsSetupCommands,
    AwsCmdLabel(usize),
    AwsCmdCommand(usize),
    AwsBroadcastCheckbox,
    CancelBtn,
    SaveBtn,
}

fn tab_slot_order(
    entry_type: EntryTypeTab,
    creating_folder: bool,
    ssh_host_count: usize,
    aws_command_count: usize,
    aws_mode: AwsExecutionMode,
) -> Vec<TabSlot> {
    let mut slots = vec![TabSlot::Name];
    if creating_folder {
        slots.push(TabSlot::InlineNewFolder);
    }
    match entry_type {
        EntryTypeTab::Command => {
            slots.extend([
                TabSlot::Command,
                TabSlot::WorkingDir,
                TabSlot::Environment,
                TabSlot::RestartCheckbox,
            ]);
        }
        EntryTypeTab::Ssh => {
            for idx in 0..ssh_host_count {
                slots.push(TabSlot::SshUser(idx));
                slots.push(TabSlot::SshHost(idx));
                slots.push(TabSlot::SshPort(idx));
            }
            slots.push(TabSlot::SshIdentityFile);
            slots.push(TabSlot::SshExtraOptions);
            if ssh_host_count > 1 {
                slots.push(TabSlot::SshBroadcastCheckbox);
            }
        }
        EntryTypeTab::AwsSession => {
            slots.extend([
                TabSlot::AwsProfile,
                TabSlot::AwsRegion,
                TabSlot::AwsWorkingDir,
                TabSlot::AwsSetupCommands,
            ]);
            for idx in 0..aws_command_count {
                slots.push(TabSlot::AwsCmdLabel(idx));
                slots.push(TabSlot::AwsCmdCommand(idx));
            }
            if aws_mode == AwsExecutionMode::Parallel && aws_command_count > 1 {
                slots.push(TabSlot::AwsBroadcastCheckbox);
            }
        }
    }
    slots.push(TabSlot::CancelBtn);
    slots.push(TabSlot::SaveBtn);
    slots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_order_command_includes_inline_folder_when_active() {
        let base = tab_slot_order(
            EntryTypeTab::Command,
            false,
            1,
            1,
            AwsExecutionMode::Sequential,
        );
        assert_eq!(
            base,
            vec![
                TabSlot::Name,
                TabSlot::Command,
                TabSlot::WorkingDir,
                TabSlot::Environment,
                TabSlot::RestartCheckbox,
                TabSlot::CancelBtn,
                TabSlot::SaveBtn,
            ]
        );

        let with_folder = tab_slot_order(
            EntryTypeTab::Command,
            true,
            1,
            1,
            AwsExecutionMode::Sequential,
        );
        assert_eq!(with_folder[0], TabSlot::Name);
        assert_eq!(with_folder[1], TabSlot::InlineNewFolder);
        assert_eq!(with_folder[2], TabSlot::Command);
    }

    #[test]
    fn tab_order_ssh_adapts_to_single_and_multi_host_rows() {
        let single = tab_slot_order(EntryTypeTab::Ssh, false, 1, 1, AwsExecutionMode::Sequential);
        assert_eq!(
            single,
            vec![
                TabSlot::Name,
                TabSlot::SshUser(0),
                TabSlot::SshHost(0),
                TabSlot::SshPort(0),
                TabSlot::SshIdentityFile,
                TabSlot::SshExtraOptions,
                TabSlot::CancelBtn,
                TabSlot::SaveBtn,
            ]
        );

        let multi = tab_slot_order(EntryTypeTab::Ssh, false, 2, 1, AwsExecutionMode::Sequential);
        assert_eq!(
            multi,
            vec![
                TabSlot::Name,
                TabSlot::SshUser(0),
                TabSlot::SshHost(0),
                TabSlot::SshPort(0),
                TabSlot::SshUser(1),
                TabSlot::SshHost(1),
                TabSlot::SshPort(1),
                TabSlot::SshIdentityFile,
                TabSlot::SshExtraOptions,
                TabSlot::SshBroadcastCheckbox,
                TabSlot::CancelBtn,
                TabSlot::SaveBtn,
            ]
        );
    }

    #[test]
    fn tab_order_aws_adapts_to_sequential_and_parallel_modes() {
        let seq = tab_slot_order(
            EntryTypeTab::AwsSession,
            false,
            1,
            2,
            AwsExecutionMode::Sequential,
        );
        assert!(!seq.contains(&TabSlot::AwsBroadcastCheckbox));
        assert_eq!(seq[5], TabSlot::AwsCmdLabel(0));
        assert_eq!(seq[6], TabSlot::AwsCmdCommand(0));
        assert_eq!(seq[7], TabSlot::AwsCmdLabel(1));
        assert_eq!(seq[8], TabSlot::AwsCmdCommand(1));

        let par = tab_slot_order(
            EntryTypeTab::AwsSession,
            false,
            1,
            2,
            AwsExecutionMode::Parallel,
        );
        assert_eq!(par[par.len() - 3], TabSlot::AwsBroadcastCheckbox);
        assert_eq!(par[par.len() - 2], TabSlot::CancelBtn);
        assert_eq!(par[par.len() - 1], TabSlot::SaveBtn);

        // Verify full forward and reverse wrap-around via next_tab_index
        let len = par.len();
        assert_eq!(next_tab_index(Some(len - 1), len, false), Some(0));
        assert_eq!(next_tab_index(Some(0), len, true), Some(len - 1));
    }
}
