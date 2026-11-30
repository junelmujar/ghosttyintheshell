use crate::model::{AwsExecutionMode, Entry, EntryKind, MultiHostLayout};
use crate::theme::Theme;
use gpui::{AnyElement, FontWeight, MouseButton, div, prelude::*, px};

/// Renders the centered stopped-entry summary card matching `ui/07-stopped-entry.png`
/// and `ui/16-light-stopped-entry.png`.
pub fn render_stopped_card<F>(entry: &Entry, theme: Theme, on_start: F) -> AnyElement
where
    F: Fn(&mut gpui::Window, &mut gpui::App) + 'static,
{
    let subtitle = match &entry.kind {
        EntryKind::Command(_) => "Starting runs this command in a new terminal in this pane.",
        EntryKind::Ssh(ssh) if ssh.hosts.len() > 1 => {
            "Starting opens one SSH terminal per host in this pane."
        }
        EntryKind::Ssh(_) => "Starting connects over SSH in a new terminal in this pane.",
        EntryKind::AwsSession(aws) if aws.execution_mode == AwsExecutionMode::Parallel => {
            "Starting runs AWS setup and opens one terminal per session command."
        }
        EntryKind::AwsSession(_) => {
            "Starting runs these AWS session commands sequentially in a new terminal."
        }
    };

    let rows = build_summary_rows(entry);

    let mut table = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .w_full()
        .rounded(px(8.0))
        .bg(theme.bg_surface)
        .border_1()
        .border_color(theme.border_subtle);

    for (idx, (label, value)) in rows.into_iter().enumerate() {
        table = table.child(
            div()
                .flex()
                .flex_shrink_0()
                .items_start()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .when(idx > 0, |el| {
                    el.border_t_1().border_color(theme.border_subtle)
                })
                .child(
                    div()
                        .w(px(140.0))
                        .flex_shrink_0()
                        .text_xs()
                        .line_height(px(18.0))
                        .text_color(theme.text_muted)
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_xs()
                        .line_height(px(18.0))
                        .font_family("Menlo")
                        .text_color(theme.text_primary)
                        .child(value),
                ),
        );
    }

    div()
        .id("stopped-card-scroll")
        .flex()
        .flex_1()
        .size_full()
        .min_h(px(0.0))
        .overflow_y_scroll()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .bg(theme.bg_terminal)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .w(px(520.0))
                .max_w_full()
                .gap(px(16.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(format!("{} is not running", entry.name)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.text_secondary)
                                .child(subtitle),
                        ),
                )
                .child(table)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            div()
                                .id("stopped-start-session-btn")
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(14.0))
                                .py(px(8.0))
                                .rounded(px(6.0))
                                .bg(theme.accent_green)
                                .text_color(theme.text_on_accent)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.9))
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    on_start(window, cx);
                                })
                                .child("▶  Start session"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .text_xs()
                                .text_color(theme.text_muted)
                                .child(kbd_chip("⌘", theme))
                                .child(kbd_chip("↵", theme))
                                .child("to start or stop"),
                        ),
                ),
        )
        .into_any_element()
}

fn kbd_chip(label: &'static str, theme: Theme) -> impl IntoElement {
    div()
        .px(px(5.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(theme.bg_surface)
        .border_1()
        .border_color(theme.border_subtle)
        .text_xs()
        .text_color(theme.text_secondary)
        .child(label)
}

fn build_summary_rows(entry: &Entry) -> Vec<(&'static str, String)> {
    match &entry.kind {
        EntryKind::Command(cmd) => {
            let env_str = if cmd.env.is_empty() {
                "None".to_string()
            } else {
                cmd.env
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let on_exit = if cmd.restart_on_exit {
                "Restart automatically"
            } else {
                "Leave stopped"
            };
            vec![
                ("Command", cmd.command.clone()),
                (
                    "Working directory",
                    cmd.working_dir.clone().unwrap_or_else(|| "~".to_string()),
                ),
                ("Environment", env_str),
                ("On exit", on_exit.to_string()),
            ]
        }
        EntryKind::Ssh(ssh) => {
            let hosts_str = if ssh.hosts.is_empty() {
                "No hosts".to_string()
            } else {
                ssh.hosts
                    .iter()
                    .map(|h| {
                        if h.port == 22 {
                            h.display_target()
                        } else {
                            format!("{}:{}", h.display_target(), h.port)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let mut rows = vec![("Hosts", hosts_str)];
            if let Some(id) = &ssh.identity_file
                && !id.trim().is_empty()
            {
                rows.push(("Identity file", id.clone()));
            }
            if !ssh.extra_options.trim().is_empty() {
                rows.push(("Extra options", ssh.extra_options.clone()));
            }
            if ssh.hosts.len() > 1 {
                let layout = match ssh.default_layout {
                    MultiHostLayout::Splits => "Split panes",
                    MultiHostLayout::Tabs => "Tabs",
                };
                rows.push(("Open hosts as", layout.to_string()));
                rows.push((
                    "Broadcast",
                    if ssh.broadcast_on_start {
                        "On by default".to_string()
                    } else {
                        "Off by default".to_string()
                    },
                ));
            }
            rows
        }
        EntryKind::AwsSession(aws) => {
            let mut rows = Vec::new();
            if let Some(p) = aws.profile.as_deref().filter(|s| !s.trim().is_empty()) {
                rows.push(("AWS Profile", p.to_string()));
            }
            if let Some(r) = aws.region.as_deref().filter(|s| !s.trim().is_empty()) {
                rows.push(("Region", r.to_string()));
            }
            if let Some(dir) = aws.working_dir.as_deref().filter(|s| !s.trim().is_empty()) {
                rows.push(("Working directory", dir.to_string()));
            }
            rows.push((
                "Execution",
                match aws.execution_mode {
                    AwsExecutionMode::Sequential => "Sequential (1 terminal)".to_string(),
                    AwsExecutionMode::Parallel => "Parallel panes".to_string(),
                },
            ));
            let setup: Vec<&str> = aws
                .setup_commands
                .iter()
                .map(String::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if !setup.is_empty() {
                rows.push(("Setup commands", setup.join(" && ")));
            }
            let cmds = aws
                .commands
                .iter()
                .enumerate()
                .filter(|(_, s)| !s.command.trim().is_empty())
                .map(
                    |(idx, s)| match s.label.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
                        Some(label) => format!("[{label}] {}", s.command.trim()),
                        None if aws.commands.len() > 1 => {
                            format!("{}. {}", idx + 1, s.command.trim())
                        }
                        None => s.command.trim().to_string(),
                    },
                )
                .collect::<Vec<_>>()
                .join("  •  ");
            rows.push(("Commands", cmds));
            if aws.execution_mode == AwsExecutionMode::Parallel && aws.commands.len() > 1 {
                let layout = match aws.default_layout {
                    MultiHostLayout::Splits => "Split panes",
                    MultiHostLayout::Tabs => "Tabs",
                };
                rows.push(("Open panes as", layout.to_string()));
                rows.push((
                    "Broadcast",
                    if aws.broadcast_on_start {
                        "On by default".to_string()
                    } else {
                        "Off by default".to_string()
                    },
                ));
            }
            rows
        }
    }
}
