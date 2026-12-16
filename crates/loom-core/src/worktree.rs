use crate::hosts::ssh_exec_args;
use crate::models::{Host, HostKind};
use anyhow::{Context, Result};
use std::process::Command;

/// Creates an isolated git worktree for a session (locally or over SSH)
/// at `<cwd>/.loom-worktrees/<session_id>` on branch `loom/<session_id>`.
pub fn create_session_worktree(host: &Host, repo_cwd: &str, session_id: &str) -> Result<String> {
    let safe_id: String = session_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let wt_path = format!("{}/.loom-worktrees/{safe_id}", repo_cwd.trim_end_matches('/'));
    let branch = format!("loom/{safe_id}");

    let out = if host.kind == HostKind::Ssh {
        let remote = format!(
            "mkdir -p '{}/.loom-worktrees' && git -C '{}' worktree add -b '{}' '{}' HEAD",
            repo_cwd.trim_end_matches('/').replace('\'', "'\\''"),
            repo_cwd.replace('\'', "'\\''"),
            branch,
            wt_path.replace('\'', "'\\''"),
        );
        let args = ssh_exec_args(host, &remote).context("missing ssh target for worktree")?;
        Command::new("ssh")
            .args(args)
            .output()
            .context("run remote git worktree add")?
    } else {
        std::fs::create_dir_all(format!("{}/.loom-worktrees", repo_cwd.trim_end_matches('/')))?;
        Command::new("git")
            .args(["-C", repo_cwd, "worktree", "add", "-b", &branch, &wt_path, "HEAD"])
            .output()
            .context("run git worktree add")?
    };

    if !out.status.success() {
        anyhow::bail!(
            "git worktree add failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(wt_path)
}
