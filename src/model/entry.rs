use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

pub type EntryId = String;
pub type FolderId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryCategory {
    Command,
    Ssh,
    AwsSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: FolderId,
    pub name: String,
    pub category: EntryCategory,
    #[serde(default)]
    pub collapsed: bool,
}

impl Folder {
    pub fn new(id: impl Into<FolderId>, name: impl Into<String>, category: EntryCategory) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            category,
            collapsed: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: EntryId,
    pub name: String,
    pub kind: EntryKind,
    /// Optional folder within this entry's category.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<FolderId>,
    /// Unix epoch seconds of the most recent run, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_epoch_secs: Option<u64>,
}

impl Entry {
    pub fn new_command(id: impl Into<String>, name: impl Into<String>, cfg: CommandConfig) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind: EntryKind::Command(cfg),
            folder_id: None,
            last_run_epoch_secs: None,
        }
    }

    pub fn new_ssh(id: impl Into<String>, name: impl Into<String>, cfg: SshConfig) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind: EntryKind::Ssh(cfg),
            folder_id: None,
            last_run_epoch_secs: None,
        }
    }

    pub fn new_aws_session(
        id: impl Into<String>,
        name: impl Into<String>,
        cfg: AwsSessionConfig,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind: EntryKind::AwsSession(cfg),
            folder_id: None,
            last_run_epoch_secs: None,
        }
    }

    pub fn category(&self) -> EntryCategory {
        self.kind.category()
    }

    pub fn is_command(&self) -> bool {
        matches!(self.kind, EntryKind::Command(_))
    }

    pub fn is_ssh(&self) -> bool {
        matches!(self.kind, EntryKind::Ssh(_))
    }

    pub fn is_aws_session(&self) -> bool {
        matches!(self.kind, EntryKind::AwsSession(_))
    }

    pub fn is_multi_host_ssh(&self) -> bool {
        matches!(&self.kind, EntryKind::Ssh(ssh) if ssh.hosts.len() > 1)
    }

    /// True when this entry opens multiple concurrent terminal panes (multi-host SSH or
    /// parallel multi-command AWS session).
    pub fn is_multi_pane(&self) -> bool {
        match &self.kind {
            EntryKind::Command(_) => false,
            EntryKind::Ssh(ssh) => ssh.hosts.len() > 1,
            EntryKind::AwsSession(aws) => {
                aws.execution_mode == AwsExecutionMode::Parallel && aws.commands.len() > 1
            }
        }
    }

    /// Sidebar subtitle when stopped (or single-pane running).
    pub fn sidebar_subtitle(&self) -> String {
        match &self.kind {
            EntryKind::Command(cmd) => cmd.command.clone(),
            EntryKind::Ssh(ssh) => match ssh.hosts.as_slice() {
                [] => "No hosts configured".to_string(),
                [single] => single.display_target(),
                many => format!("{} hosts", many.len()),
            },
            EntryKind::AwsSession(aws) => {
                let n = aws.total_command_count();
                let count_label = if n == 1 {
                    "1 command".to_string()
                } else {
                    format!("{n} commands")
                };
                match aws
                    .profile
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(profile) => format!("{profile} · {count_label}"),
                    None => count_label,
                }
            }
        }
    }

    /// Header metadata subtitle (e.g. `command · ~/code/storefront`, `ssh · 4 hosts`, `aws · prod · 3 commands`).
    pub fn header_subtitle(&self) -> String {
        match &self.kind {
            EntryKind::Command(cmd) => {
                let dir = cmd.working_dir.as_deref().unwrap_or("~");
                format!("command · {dir}")
            }
            EntryKind::Ssh(ssh) => match ssh.hosts.as_slice() {
                [] => "ssh · 0 hosts".to_string(),
                [single] => format!("ssh · port {}", single.port),
                many => format!("ssh · {} hosts", many.len()),
            },
            EntryKind::AwsSession(aws) => {
                let mut parts = vec!["aws".to_string()];
                if let Some(p) = aws
                    .profile
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    parts.push(p.to_string());
                }
                if let Some(r) = aws
                    .region
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    parts.push(r.to_string());
                }
                let n = aws.total_command_count();
                parts.push(if n == 1 {
                    "1 command".to_string()
                } else {
                    format!("{n} commands")
                });
                parts.join(" · ")
            }
        }
    }

    /// Case-insensitive filter match across name, command, working dir, SSH hosts, and AWS profile/region/steps.
    pub fn matches_filter(&self, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        if self.name.to_ascii_lowercase().contains(&q) {
            return true;
        }
        match &self.kind {
            EntryKind::Command(cmd) => {
                cmd.command.to_ascii_lowercase().contains(&q)
                    || cmd
                        .working_dir
                        .as_deref()
                        .is_some_and(|d| d.to_ascii_lowercase().contains(&q))
            }
            EntryKind::Ssh(ssh) => ssh.hosts.iter().any(|h| {
                h.host.to_ascii_lowercase().contains(&q)
                    || h.user
                        .as_deref()
                        .is_some_and(|u| u.to_ascii_lowercase().contains(&q))
                    || h.display_target().to_ascii_lowercase().contains(&q)
            }),
            EntryKind::AwsSession(aws) => {
                aws.profile
                    .as_deref()
                    .is_some_and(|p| p.to_ascii_lowercase().contains(&q))
                    || aws
                        .region
                        .as_deref()
                        .is_some_and(|r| r.to_ascii_lowercase().contains(&q))
                    || aws
                        .setup_commands
                        .iter()
                        .any(|c| c.to_ascii_lowercase().contains(&q))
                    || aws.commands.iter().any(|s| {
                        s.command.to_ascii_lowercase().contains(&q)
                            || s.label
                                .as_deref()
                                .is_some_and(|l| l.to_ascii_lowercase().contains(&q))
                    })
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EntryKind {
    Command(CommandConfig),
    Ssh(SshConfig),
    AwsSession(AwsSessionConfig),
}

impl EntryKind {
    pub fn category(&self) -> EntryCategory {
        match self {
            Self::Command(_) => EntryCategory::Command,
            Self::Ssh(_) => EntryCategory::Ssh,
            Self::AwsSession(_) => EntryCategory::AwsSession,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandConfig {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub restart_on_exit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshConfig {
    pub hosts: Vec<SshHost>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    /// Extra ssh flags split cleanly into argv tokens (never passed through a shell).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub extra_options: String,
    #[serde(default)]
    pub default_layout: MultiHostLayout,
    #[serde(default)]
    pub broadcast_on_start: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshHost {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
}

pub const fn default_ssh_port() -> u16 {
    22
}

impl SshHost {
    pub fn new(user: Option<String>, host: impl Into<String>, port: u16) -> Self {
        Self {
            user: user.filter(|u| !u.trim().is_empty()),
            host: host.into(),
            port,
        }
    }

    pub fn display_target(&self) -> String {
        match &self.user {
            Some(user) if !user.is_empty() => format!("{user}@{}", self.host),
            _ => self.host.clone(),
        }
    }

    /// Short tab label (e.g. `web-01` from `web-01.prod.internal`).
    pub fn short_label(&self) -> &str {
        self.host.split('.').next().unwrap_or(&self.host)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwsExecutionMode {
    /// Run all commands sequentially in a single terminal (`set -e`).
    #[default]
    Sequential,
    /// Run optional `setup_commands` first, then open one terminal pane per step in `commands`.
    Parallel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwsCommandStep {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub command: String,
}

impl AwsCommandStep {
    pub fn new(label: Option<String>, command: impl Into<String>) -> Self {
        Self {
            label: label.filter(|l| !l.trim().is_empty()),
            command: command.into(),
        }
    }

    pub fn display_label(&self, index: usize) -> String {
        self.label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("step-{}", index + 1))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwsSessionConfig {
    /// Optional AWS CLI profile injected via `AWS_PROFILE` env var.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Optional AWS region injected via `AWS_REGION` env var.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Optional pre-flight commands (e.g., `aws sso login`) run sequentially before parallel panes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setup_commands: Vec<String>,
    /// Ordered session commands (run sequentially in one terminal or in parallel panes).
    pub commands: Vec<AwsCommandStep>,
    #[serde(default)]
    pub execution_mode: AwsExecutionMode,
    #[serde(default)]
    pub default_layout: MultiHostLayout,
    #[serde(default)]
    pub broadcast_on_start: bool,
}

impl AwsSessionConfig {
    pub fn total_command_count(&self) -> usize {
        self.setup_commands
            .iter()
            .filter(|c| !c.trim().is_empty())
            .count()
            + self
                .commands
                .iter()
                .filter(|s| !s.command.trim().is_empty())
                .count()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultiHostLayout {
    #[default]
    Splits,
    Tabs,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiPreferences {
    #[serde(default)]
    pub theme: ThemePreference,
    #[serde(default = "default_sidebar_open")]
    pub sidebar_open: bool,
    #[serde(default = "default_scrollback_lines")]
    pub scrollback_lines: usize,
}

const fn default_sidebar_open() -> bool {
    true
}

const fn default_scrollback_lines() -> usize {
    10_000
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            sidebar_open: default_sidebar_open(),
            scrollback_lines: default_scrollback_lines(),
        }
    }
}

/// Generate a lightweight, dependency-free unique entry ID.
pub fn generate_entry_id(prefix: &str) -> EntryId {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{nanos:x}-{seq}")
}

/// Generate a lightweight, dependency-free unique folder ID.
pub fn generate_folder_id() -> FolderId {
    generate_entry_id("fld")
}

/// Computes a non-colliding duplicate name (`<base> copy`, `<base> copy 2`, …) given existing names.
pub fn next_duplicate_name<'a>(
    base_name: &str,
    existing_names: impl IntoIterator<Item = &'a str>,
) -> String {
    let taken: std::collections::HashSet<String> = existing_names
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();

    let stem = strip_copy_suffix(base_name.trim());
    let first = format!("{stem} copy");
    if !taken.contains(&first.to_ascii_lowercase()) {
        return first;
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{stem} copy {n}");
        if !taken.contains(&candidate.to_ascii_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

fn strip_copy_suffix(name: &str) -> &str {
    if let Some(stem) = name.strip_suffix(" copy") {
        return stem.trim_end();
    }
    if let Some((prefix, tail)) = name.rsplit_once(" copy ")
        && !tail.is_empty()
        && tail.chars().all(|c| c.is_ascii_digit())
    {
        return prefix.trim_end();
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_short_label_extracts_first_segment() {
        let host = SshHost::new(Some("ops".into()), "web-01.prod.internal", 22);
        assert_eq!(host.short_label(), "web-01");
        assert_eq!(host.display_target(), "ops@web-01.prod.internal");
    }

    #[test]
    fn entry_filter_matches_name_command_and_hosts() {
        let entry = Entry::new_ssh(
            "fleet-1",
            "Web fleet",
            SshConfig {
                hosts: vec![
                    SshHost::new(Some("ops".into()), "web-01.prod.internal", 22),
                    SshHost::new(Some("ops".into()), "web-02.prod.internal", 22),
                ],
                identity_file: Some("~/.ssh/ops_ed25519".into()),
                extra_options: String::new(),
                default_layout: MultiHostLayout::Splits,
                broadcast_on_start: true,
            },
        );
        assert!(entry.matches_filter("fleet"));
        assert!(entry.matches_filter("web-02"));
        assert!(entry.matches_filter("OPS@WEB-01"));
        assert!(!entry.matches_filter("postgres"));
    }

    #[test]
    fn aws_session_entry_serializes_roundtrips_and_filters() {
        let entry = Entry::new_aws_session(
            "aws-prod",
            "Prod EKS & SSM",
            AwsSessionConfig {
                profile: Some("prod-admin".into()),
                region: Some("ap-southeast-2".into()),
                working_dir: Some("~/infra".into()),
                env: BTreeMap::new(),
                setup_commands: vec!["aws sso login".into()],
                commands: vec![
                    AwsCommandStep::new(Some("api".into()), "aws ssm start-session --target i-111"),
                    AwsCommandStep::new(
                        Some("worker".into()),
                        "aws ssm start-session --target i-222",
                    ),
                ],
                execution_mode: AwsExecutionMode::Parallel,
                default_layout: MultiHostLayout::Splits,
                broadcast_on_start: false,
            },
        );

        assert!(entry.is_aws_session());
        assert!(entry.is_multi_pane());
        assert_eq!(entry.sidebar_subtitle(), "prod-admin · 3 commands");
        assert_eq!(
            entry.header_subtitle(),
            "aws · prod-admin · ap-southeast-2 · 3 commands"
        );
        assert!(entry.matches_filter("ap-southeast-2"));
        assert!(entry.matches_filter("i-222"));
        assert!(entry.matches_filter("sso login"));

        let json = serde_json::to_string(&entry).expect("serialize aws entry");
        assert!(json.contains("\"type\":\"aws_session\""));
        let decoded: Entry = serde_json::from_str(&json).expect("deserialize aws entry");
        assert_eq!(decoded, entry);
    }

    #[test]
    fn folder_and_entry_folder_id_roundtrip_and_stay_backward_compatible() {
        let folder = Folder::new("fld-1", "Production", EntryCategory::Ssh);
        let f_json = serde_json::to_string(&folder).expect("serialize folder");
        let f_dec: Folder = serde_json::from_str(&f_json).expect("deserialize folder");
        assert_eq!(f_dec, folder);

        // Legacy JSON without `folder_id` deserializes cleanly to `None`.
        let legacy =
            r#"{"id":"cmd-1","name":"Dev","kind":{"type":"command","command":"pnpm dev"}}"#;
        let legacy_entry: Entry = serde_json::from_str(legacy).expect("deserialize legacy entry");
        assert_eq!(legacy_entry.folder_id, None);
        assert_eq!(legacy_entry.category(), EntryCategory::Command);

        // With `folder_id` populated, roundtrips cleanly.
        let mut with_folder = legacy_entry;
        with_folder.folder_id = Some("fld-1".into());
        let json = serde_json::to_string(&with_folder).expect("serialize entry with folder");
        assert!(json.contains("\"folder_id\":\"fld-1\""));
        let decoded: Entry = serde_json::from_str(&json).expect("deserialize entry with folder");
        assert_eq!(decoded.folder_id.as_deref(), Some("fld-1"));
    }

    #[test]
    fn next_duplicate_name_avoids_collisions_and_strips_copy_suffix() {
        assert_eq!(
            next_duplicate_name("Web fleet", ["Web fleet"]),
            "Web fleet copy"
        );
        assert_eq!(
            next_duplicate_name("Web fleet", ["Web fleet", "web fleet copy"]),
            "Web fleet copy 2"
        );
        assert_eq!(
            next_duplicate_name("Web fleet copy", ["Web fleet", "Web fleet copy"]),
            "Web fleet copy 2"
        );
        assert_eq!(
            next_duplicate_name(
                "Web fleet copy 2",
                ["Web fleet", "Web fleet copy", "Web fleet copy 2"]
            ),
            "Web fleet copy 3"
        );
    }
}
