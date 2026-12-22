use crate::models::{Host, HostKind};
use std::path::Path;

/// Parses an OpenSSH config file (`~/.ssh/config`) into `Host` entries.
/// Skips wildcard patterns (`*`, `?`) and `Match` blocks.
pub fn parse_ssh_config(contents: &str) -> Vec<Host> {
    let mut hosts = Vec::new();
    let mut current_alias: Option<String> = None;
    let mut current_user: Option<String> = None;
    let mut current_hostname: Option<String> = None;

    let flush = |alias: Option<String>,
                 user: Option<String>,
                 hostname: Option<String>,
                 out: &mut Vec<Host>| {
        let Some(alias) = alias else { return };
        if alias.contains('*') || alias.contains('?') {
            return;
        }
        let target = hostname.as_deref().unwrap_or(&alias);
        let uri = match user {
            Some(u) if !u.is_empty() => format!("ssh://{u}@{target}"),
            _ => format!("ssh://{alias}"),
        };
        out.push(Host {
            id: format!("ssh:{alias}"),
            name: alias,
            kind: HostKind::Ssh,
            ssh_uri: Some(uri),
            rex_enabled: true,
            default_repo_root: None,
        });
    };

    for raw_line in contents.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let val = parts.collect::<Vec<_>>().join(" ");
        if val.is_empty() {
            continue;
        }
        if key.eq_ignore_ascii_case("Host") {
            flush(
                current_alias.take(),
                current_user.take(),
                current_hostname.take(),
                &mut hosts,
            );
            // Take the first non-negated host alias on the line.
            current_alias = val
                .split_whitespace()
                .find(|t| !t.starts_with('!'))
                .map(|s| s.to_string());
        } else if key.eq_ignore_ascii_case("User") {
            current_user = Some(val);
        } else if key.eq_ignore_ascii_case("HostName") {
            current_hostname = Some(val);
        }
    }
    flush(current_alias, current_user, current_hostname, &mut hosts);
    hosts
}

pub fn discover_ssh_hosts(ssh_config_path: impl AsRef<Path>) -> Vec<Host> {
    match std::fs::read_to_string(ssh_config_path) {
        Ok(contents) => parse_ssh_config(&contents),
        Err(_) => Vec::new(),
    }
}

pub fn local_host() -> Host {
    Host {
        id: "local".into(),
        name: "local".into(),
        kind: HostKind::Local,
        ssh_uri: None,
        rex_enabled: true,
        default_repo_root: None,
    }
}

/// The `[user@]host[:port]` part of an SSH host's URI.
pub fn ssh_target(host: &Host) -> Option<String> {
    if host.kind != HostKind::Ssh {
        return None;
    }
    Some(
        host.ssh_uri
            .as_deref()
            .map(|u| u.strip_prefix("ssh://").unwrap_or(u))
            .unwrap_or(&host.name)
            .to_string(),
    )
}

/// `ssh` options shared by every Loom connection to a host: one multiplexed
/// master connection, kept for 10 minutes after the last use, with keepalives
/// so dead tunnels are detected and torn down instead of hanging.
pub fn ssh_master_opts() -> Vec<String> {
    [
        "-o",
        "ControlMaster=auto",
        "-o",
        "ControlPersist=600",
        "-o",
        "ControlPath=/tmp/loom-ssh-%r@%h:%p",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// Builds non-interactive `ssh -T` arguments that run `remote_cmd` on `host`.
pub fn ssh_exec_args(host: &Host, remote_cmd: &str) -> Option<Vec<String>> {
    let target = ssh_target(host)?;
    let mut args = vec!["-T".to_string()];
    args.extend(ssh_master_opts());
    args.extend(["-o".into(), "BatchMode=yes".into(), target, remote_cmd.to_string()]);
    Some(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ssh_config_aliases_and_skips_wildcards() {
        let cfg = r#"
# Dev machines
Host devbox
    HostName 10.0.0.42
    User tim

Host gpu-rig
    User ubuntu

Host *
    ServerAliveInterval 60
"#;
        let hosts = parse_ssh_config(cfg);
        assert_eq!(hosts.len(), 2);
        assert_eq!(hosts[0].name, "devbox");
        assert_eq!(hosts[0].ssh_uri.as_deref(), Some("ssh://tim@10.0.0.42"));
        assert_eq!(hosts[1].name, "gpu-rig");
        assert_eq!(hosts[1].ssh_uri.as_deref(), Some("ssh://ubuntu@gpu-rig"));
    }

    #[test]
    fn builds_ssh_exec_args() {
        let h = Host {
            id: "ssh:devbox".into(),
            name: "devbox".into(),
            kind: HostKind::Ssh,
            ssh_uri: Some("ssh://tim@devbox".into()),
            rex_enabled: true,
            default_repo_root: None,
        };
        let ssh = ssh_exec_args(&h, "agy acp").unwrap();
        assert!(ssh.contains(&"tim@devbox".to_string()));
        assert!(ssh.contains(&"agy acp".to_string()));
        assert!(ssh.windows(2).any(|w| w == ["-o", "ServerAliveInterval=15"]));
        assert!(ssh.windows(2).any(|w| w == ["-o", "ServerAliveCountMax=3"]));
    }

    #[test]
    fn ssh_master_opts_include_keepalives() {
        let opts = ssh_master_opts();
        assert!(opts.windows(2).any(|w| w == ["-o", "ControlMaster=auto"]));
        assert!(opts.windows(2).any(|w| w == ["-o", "ControlPersist=600"]));
        assert!(opts.windows(2).any(|w| w == ["-o", "ServerAliveInterval=15"]));
        assert!(opts.windows(2).any(|w| w == ["-o", "ServerAliveCountMax=3"]));
    }
}
