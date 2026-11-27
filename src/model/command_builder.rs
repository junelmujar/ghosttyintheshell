use crate::model::entry::{
    AwsCommandStep, AwsSessionConfig, CommandConfig, Entry, EntryKind, SshConfig, SshHost,
    default_ssh_port,
};
use std::collections::BTreeMap;
use thiserror::Error;

const FORBIDDEN_AWS_SECRET_KEYS: [&str; 3] = [
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
];

/// Safe, shell-injection-free process launch specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub program: String,
    pub args: Vec<String>,
    pub working_dir: Option<String>,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CommandPreviewError {
    #[error("command cannot be empty")]
    EmptyCommand,
    #[error("SSH host cannot be empty")]
    EmptyHost,
    #[error("SSH hostname '{0}' cannot start with '-'")]
    InvalidHostPrefix(String),
    #[error("SSH username '{0}' contains invalid characters")]
    InvalidUser(String),
    #[error("unterminated quote in extra SSH options")]
    UnterminatedQuote,
    #[error("AWS profile '{0}' contains invalid characters")]
    InvalidAwsProfile(String),
    #[error("AWS region '{0}' contains invalid characters")]
    InvalidAwsRegion(String),
    #[error("AWS session requires at least one command")]
    EmptyAwsCommands,
    #[error("static AWS credential '{0}' must not be stored in entry environment variables")]
    ForbiddenSecretEnvKey(String),
}

/// Parses a pasted SSH target string into `(Option<user>, host, Option<port>)`.
///
/// Supported forms:
/// - `ops@web-01.prod.internal:2222`
/// - `ops@web-01.prod.internal`
/// - `web-01.prod.internal:2222`
/// - `ops@[2001:db8::1]:2222`
/// - `[2001:db8::1]:2222`
/// - `web-01.prod.internal`
pub fn parse_ssh_host_paste(input: &str) -> Option<SshHost> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }

    let (user, host_port) = match trimmed.rsplit_once('@') {
        Some((u, rest)) if !u.is_empty() && !rest.is_empty() => (Some(u.to_string()), rest),
        Some(_) => return None,
        None => (None, trimmed),
    };

    let (host, port) = if let Some(rest) = host_port.strip_prefix('[') {
        // Bracketed IPv6 literal: [::1] or [::1]:2222
        let (addr, tail) = rest.split_once(']')?;
        if addr.is_empty() {
            return None;
        }
        let port = if tail.is_empty() {
            default_ssh_port()
        } else {
            let port_str = tail.strip_prefix(':')?;
            port_str.parse::<u16>().ok()?
        };
        (addr.to_string(), port)
    } else if host_port.matches(':').count() == 1 {
        let (h, p) = host_port.split_once(':')?;
        if h.is_empty() {
            return None;
        }
        let port = p.parse::<u16>().ok()?;
        (h.to_string(), port)
    } else {
        (host_port.to_string(), default_ssh_port())
    };

    if host.is_empty() || port == 0 {
        return None;
    }

    Some(SshHost { user, host, port })
}

/// Tokenizes extra SSH options with basic single/double quote and backslash escaping,
/// without ever invoking a shell.
pub fn split_ssh_options(input: &str) -> Result<Vec<String>, CommandPreviewError> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut has_token = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            has_token = true;
            continue;
        }

        match ch {
            '\\' if !in_single => {
                escaped = true;
                has_token = true;
            }
            '\'' if !in_double => {
                in_single = !in_single;
                has_token = true;
            }
            '"' if !in_single => {
                in_double = !in_double;
                has_token = true;
            }
            c if c.is_whitespace() && !in_single && !in_double => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            c => {
                current.push(c);
                has_token = true;
            }
        }
    }

    if in_single || in_double || escaped {
        return Err(CommandPreviewError::UnterminatedQuote);
    }

    if has_token {
        tokens.push(current);
    }

    Ok(tokens)
}

/// Builds a safe `LaunchSpec` for a local `Command` entry.
///
/// `working_dir` and `env` are passed directly to the OS process spawner rather than
/// interpolated into a shell command string.
pub fn build_command_launch(cfg: &CommandConfig) -> Result<LaunchSpec, CommandPreviewError> {
    let cmd = cfg.command.trim();
    if cmd.is_empty() {
        return Err(CommandPreviewError::EmptyCommand);
    }

    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    Ok(LaunchSpec {
        program: shell,
        args: vec!["-lc".to_string(), cmd.to_string()],
        working_dir: cfg
            .working_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        env: cfg.env.clone(),
    })
}

/// Builds a safe, shell-free `/usr/bin/ssh` `LaunchSpec` for a single host in an `SshConfig`.
///
/// Explicitly inserts `--` before `user@host` and rejects hostnames starting with `-`
/// to prevent SSH option injection.
pub fn build_ssh_launch(
    cfg: &SshConfig,
    host: &SshHost,
) -> Result<LaunchSpec, CommandPreviewError> {
    let host_str = host.host.trim();
    if host_str.is_empty() {
        return Err(CommandPreviewError::EmptyHost);
    }
    if host_str.starts_with('-') {
        return Err(CommandPreviewError::InvalidHostPrefix(host_str.to_string()));
    }

    if let Some(user) = host
        .user
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        && (user.starts_with('-') || user.chars().any(char::is_whitespace))
    {
        return Err(CommandPreviewError::InvalidUser(user.to_string()));
    }

    let mut args = Vec::new();

    if let Some(identity) = cfg
        .identity_file
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("-i".to_string());
        args.push(identity.to_string());
    }

    if host.port != default_ssh_port() {
        args.push("-p".to_string());
        args.push(host.port.to_string());
    }

    if !cfg.extra_options.trim().is_empty() {
        args.extend(split_ssh_options(&cfg.extra_options)?);
    }

    args.push("--".to_string());
    args.push(host.display_target());

    Ok(LaunchSpec {
        program: "/usr/bin/ssh".to_string(),
        args,
        working_dir: None,
        env: BTreeMap::new(),
    })
}

/// Validates an AWS profile name (alphanumeric plus `-`, `_`, `.`, `/`, `:`, `@`).
pub fn validate_aws_profile(profile: &str) -> Result<(), CommandPreviewError> {
    let trimmed = profile.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let valid = trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '@'));
    if !valid || trimmed.starts_with('-') {
        return Err(CommandPreviewError::InvalidAwsProfile(trimmed.to_string()));
    }
    Ok(())
}

/// Validates an AWS region identifier (e.g., `ap-southeast-2`, `us-east-1`).
pub fn validate_aws_region(region: &str) -> Result<(), CommandPreviewError> {
    let trimmed = region.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let valid = trimmed
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !trimmed.starts_with('-')
        && !trimmed.ends_with('-');
    if !valid {
        return Err(CommandPreviewError::InvalidAwsRegion(trimmed.to_string()));
    }
    Ok(())
}

fn build_aws_env(cfg: &AwsSessionConfig) -> Result<BTreeMap<String, String>, CommandPreviewError> {
    for key in cfg.env.keys() {
        let upper = key.trim().to_ascii_uppercase();
        if FORBIDDEN_AWS_SECRET_KEYS.contains(&upper.as_str()) {
            return Err(CommandPreviewError::ForbiddenSecretEnvKey(key.clone()));
        }
    }

    let mut env = cfg.env.clone();

    if let Some(profile) = cfg
        .profile
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_aws_profile(profile)?;
        env.insert("AWS_PROFILE".to_string(), profile.to_string());
    }

    if let Some(region) = cfg
        .region
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_aws_region(region)?;
        env.insert("AWS_REGION".to_string(), region.to_string());
    }

    Ok(env)
}

/// Builds a single-terminal fail-fast `LaunchSpec` running all `setup_commands` and
/// `commands` sequentially (`set -e`) with `AWS_PROFILE`/`AWS_REGION` injected via `env`.
pub fn build_aws_sequential_launch(
    cfg: &AwsSessionConfig,
) -> Result<LaunchSpec, CommandPreviewError> {
    let env = build_aws_env(cfg)?;
    let mut lines: Vec<&str> = cfg
        .setup_commands
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    lines.extend(
        cfg.commands
            .iter()
            .map(|s| s.command.trim())
            .filter(|s| !s.is_empty()),
    );

    if lines.is_empty() {
        return Err(CommandPreviewError::EmptyAwsCommands);
    }

    let script = if lines.len() == 1 {
        lines[0].to_string()
    } else {
        format!("set -e\n{}", lines.join("\n"))
    };

    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    Ok(LaunchSpec {
        program: shell,
        args: vec!["-lc".to_string(), script],
        working_dir: cfg
            .working_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        env,
    })
}

/// Builds a pre-flight `LaunchSpec` for `setup_commands` in Parallel mode, or `Ok(None)`
/// if no setup commands are configured.
pub fn build_aws_setup_launch(
    cfg: &AwsSessionConfig,
) -> Result<Option<LaunchSpec>, CommandPreviewError> {
    let env = build_aws_env(cfg)?;
    let lines: Vec<&str> = cfg
        .setup_commands
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    if lines.is_empty() {
        return Ok(None);
    }

    let script = if lines.len() == 1 {
        lines[0].to_string()
    } else {
        format!("set -e\n{}", lines.join("\n"))
    };

    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    Ok(Some(LaunchSpec {
        program: shell,
        args: vec!["-lc".to_string(), script],
        working_dir: cfg
            .working_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        env,
    }))
}

/// Builds a `LaunchSpec` for a single command step in an `AwsSessionConfig`.
pub fn build_aws_step_launch(
    cfg: &AwsSessionConfig,
    step: &AwsCommandStep,
) -> Result<LaunchSpec, CommandPreviewError> {
    let env = build_aws_env(cfg)?;
    let cmd = step.command.trim();
    if cmd.is_empty() {
        return Err(CommandPreviewError::EmptyCommand);
    }

    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    Ok(LaunchSpec {
        program: shell,
        args: vec!["-lc".to_string(), cmd.to_string()],
        working_dir: cfg
            .working_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        env,
    })
}

/// Formats the human-readable `RUNS` preview shown in the New/Edit Entry modal.
pub fn format_runs_preview(entry: &Entry) -> Vec<String> {
    match &entry.kind {
        EntryKind::Command(cmd) => vec![format_command_preview(cmd)],
        EntryKind::Ssh(ssh) => ssh
            .hosts
            .iter()
            .filter(|h| !h.host.trim().is_empty())
            .map(|h| format_ssh_preview(ssh, h))
            .collect(),
        EntryKind::AwsSession(aws) => format_aws_preview(aws),
    }
}

pub fn format_aws_preview(cfg: &AwsSessionConfig) -> Vec<String> {
    let mut env_prefix = Vec::new();
    if let Some(p) = cfg
        .profile
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        env_prefix.push(format!("AWS_PROFILE={p}"));
    }
    if let Some(r) = cfg
        .region
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        env_prefix.push(format!("AWS_REGION={r}"));
    }
    let prefix = if env_prefix.is_empty() {
        String::new()
    } else {
        format!("{} ", env_prefix.join(" "))
    };

    let mut lines = Vec::new();
    for setup in cfg
        .setup_commands
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push(format!("[setup] {prefix}{setup}"));
    }
    for step in &cfg.commands {
        let cmd = step.command.trim();
        if cmd.is_empty() {
            continue;
        }
        match step
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(label) => lines.push(format!("[{label}] {prefix}{cmd}")),
            None => lines.push(format!("{prefix}{cmd}")),
        }
    }
    lines
}

pub fn format_command_preview(cfg: &CommandConfig) -> String {
    let mut parts = Vec::new();

    if let Some(dir) = cfg
        .working_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("cd {dir} &&"));
    }

    for (k, v) in &cfg.env {
        parts.push(format!("{k}={v}"));
    }

    if !cfg.command.trim().is_empty() {
        parts.push(cfg.command.trim().to_string());
    }

    parts.join(" ")
}

pub fn format_ssh_preview(cfg: &SshConfig, host: &SshHost) -> String {
    let mut parts = vec!["ssh".to_string()];

    if let Some(identity) = cfg
        .identity_file
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push("-i".to_string());
        parts.push(identity.to_string());
    }

    if host.port != default_ssh_port() {
        parts.push("-p".to_string());
        parts.push(host.port.to_string());
    }

    if !cfg.extra_options.trim().is_empty() {
        parts.push(cfg.extra_options.trim().to_string());
    }

    parts.push(host.display_target());
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::entry::{AwsExecutionMode, MultiHostLayout};

    #[test]
    fn paste_parser_handles_common_and_ipv6_forms() {
        assert_eq!(
            parse_ssh_host_paste("ops@web-01.prod.internal:2222"),
            Some(SshHost::new(
                Some("ops".into()),
                "web-01.prod.internal",
                2222
            ))
        );
        assert_eq!(
            parse_ssh_host_paste("deploy@bastion.internal"),
            Some(SshHost::new(Some("deploy".into()), "bastion.internal", 22))
        );
        assert_eq!(
            parse_ssh_host_paste("db-staging.internal:2222"),
            Some(SshHost::new(None, "db-staging.internal", 2222))
        );
        assert_eq!(
            parse_ssh_host_paste("ops@[2001:db8::1]:2200"),
            Some(SshHost::new(Some("ops".into()), "2001:db8::1", 2200))
        );
        assert_eq!(parse_ssh_host_paste("user@host:0"), None);
        assert_eq!(parse_ssh_host_paste("bad host with spaces"), None);
    }

    #[test]
    fn ssh_launch_prevents_flag_injection_and_uses_argv() {
        let ssh = SshConfig {
            hosts: vec![],
            identity_file: Some("~/.ssh/ops_ed25519".into()),
            extra_options: "-A -L 5433:localhost:5432".into(),
            default_layout: MultiHostLayout::Splits,
            broadcast_on_start: true,
        };

        let malicious = SshHost::new(None, "-oProxyCommand=evil", 22);
        assert_eq!(
            build_ssh_launch(&ssh, &malicious),
            Err(CommandPreviewError::InvalidHostPrefix(
                "-oProxyCommand=evil".into()
            ))
        );

        let valid = SshHost::new(Some("admin".into()), "db-staging.internal", 2222);
        let spec = build_ssh_launch(&ssh, &valid).expect("valid ssh spec");
        assert_eq!(spec.program, "/usr/bin/ssh");
        assert_eq!(
            spec.args,
            vec![
                "-i",
                "~/.ssh/ops_ed25519",
                "-p",
                "2222",
                "-A",
                "-L",
                "5433:localhost:5432",
                "--",
                "admin@db-staging.internal"
            ]
        );
    }

    #[test]
    fn runs_preview_matches_ui_mockups() {
        let mut env = BTreeMap::new();
        env.insert("PORT".into(), "6006".into());
        let cmd = CommandConfig {
            command: "pnpm storybook".into(),
            working_dir: Some("~/code/storefront".into()),
            env,
            restart_on_exit: false,
        };
        assert_eq!(
            format_command_preview(&cmd),
            "cd ~/code/storefront && PORT=6006 pnpm storybook"
        );

        let ssh = SshConfig {
            hosts: vec![SshHost::new(Some("deploy".into()), "bastion.internal", 22)],
            identity_file: Some("~/.ssh/id_ed25519".into()),
            extra_options: "-A".into(),
            default_layout: MultiHostLayout::Splits,
            broadcast_on_start: false,
        };
        assert_eq!(
            format_ssh_preview(&ssh, &ssh.hosts[0]),
            "ssh -i ~/.ssh/id_ed25519 -A deploy@bastion.internal"
        );
    }

    #[test]
    fn aws_launch_injects_profile_region_via_env_and_rejects_secrets_or_bad_names() {
        let cfg = AwsSessionConfig {
            profile: Some("prod-admin".into()),
            region: Some("ap-southeast-2".into()),
            working_dir: Some("~/infra".into()),
            env: BTreeMap::new(),
            setup_commands: vec!["aws sso login".into()],
            commands: vec![
                AwsCommandStep::new(Some("eks".into()), "aws eks update-kubeconfig --name prod"),
                AwsCommandStep::new(Some("ssm".into()), "aws ssm start-session --target i-12345"),
            ],
            execution_mode: AwsExecutionMode::Sequential,
            default_layout: MultiHostLayout::Splits,
            broadcast_on_start: false,
        };

        let seq = build_aws_sequential_launch(&cfg).expect("valid sequential spec");
        assert_eq!(
            seq.env.get("AWS_PROFILE").map(String::as_str),
            Some("prod-admin")
        );
        assert_eq!(
            seq.env.get("AWS_REGION").map(String::as_str),
            Some("ap-southeast-2")
        );
        assert_eq!(
            seq.args[1],
            "set -e\naws sso login\naws eks update-kubeconfig --name prod\naws ssm start-session --target i-12345"
        );

        let setup = build_aws_setup_launch(&cfg)
            .expect("setup")
            .expect("some setup");
        assert_eq!(setup.args[1], "aws sso login");

        let step = build_aws_step_launch(&cfg, &cfg.commands[1]).expect("step spec");
        assert_eq!(step.args[1], "aws ssm start-session --target i-12345");
        assert_eq!(
            step.env.get("AWS_PROFILE").map(String::as_str),
            Some("prod-admin")
        );

        assert_eq!(
            format_aws_preview(&cfg),
            vec![
                "[setup] AWS_PROFILE=prod-admin AWS_REGION=ap-southeast-2 aws sso login",
                "[eks] AWS_PROFILE=prod-admin AWS_REGION=ap-southeast-2 aws eks update-kubeconfig --name prod",
                "[ssm] AWS_PROFILE=prod-admin AWS_REGION=ap-southeast-2 aws ssm start-session --target i-12345",
            ]
        );

        // Reject shell metacharacters in profile & region
        let mut bad_profile = cfg.clone();
        bad_profile.profile = Some("prod;rm -rf /".into());
        assert_eq!(
            build_aws_sequential_launch(&bad_profile),
            Err(CommandPreviewError::InvalidAwsProfile(
                "prod;rm -rf /".into()
            ))
        );

        let mut bad_region = cfg.clone();
        bad_region.region = Some("US-EAST-1".into());
        assert_eq!(
            build_aws_sequential_launch(&bad_region),
            Err(CommandPreviewError::InvalidAwsRegion("US-EAST-1".into()))
        );

        // Reject static plaintext AWS secret keys in env
        let mut secret_env = cfg;
        secret_env
            .env
            .insert("AWS_SECRET_ACCESS_KEY".into(), "supersecret".into());
        assert_eq!(
            build_aws_sequential_launch(&secret_env),
            Err(CommandPreviewError::ForbiddenSecretEnvKey(
                "AWS_SECRET_ACCESS_KEY".into()
            ))
        );
    }
}
