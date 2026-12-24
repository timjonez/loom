use crate::hosts::ssh_exec_args;
use crate::models::{Host, HostKind, Workstream};
use anyhow::{Context, Result, bail};
use std::process::{Command, Output};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedWorktree {
    pub path: String,
    pub branch: String,
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeState {
    pub path: String,
    pub exists: bool,
    /// `None` when the worktree is missing or HEAD is detached.
    pub branch: Option<String>,
    pub dirty: bool,
    /// Commits on this branch that are not on any other local or remote branch.
    pub unpushed_commits: usize,
}

impl WorktreeState {
    /// True when removing the worktree and branch cannot lose work.
    pub fn is_safe_to_remove(&self) -> bool {
        !self.exists || (!self.dirty && self.unpushed_commits == 0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveOutcome {
    pub worktree_removed: bool,
    /// Set when the branch could not be deleted without force (e.g. unmerged).
    pub branch_kept: Option<String>,
}

/// Lowercase kebab-case slug, at most 32 chars, never empty.
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 32 {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "workstream".into() } else { out }
}

/// First 8 alphanumeric chars after any `x-` style prefix (e.g. `s-`, `u-`).
pub fn short_id(id: &str) -> String {
    let body = match id.split_once('-') {
        Some((prefix, rest)) if prefix.len() <= 2 && !rest.is_empty() => rest,
        _ => id,
    };
    let s: String = body
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if s.is_empty() { "x".into() } else { s }
}

/// `loom/<workstream-slug>-<workstream-short-id>/<session-short-id>`. The workstream short id
/// keeps same-titled workstreams apart.
pub fn worktree_branch(workstream: &Workstream, session_id: &str) -> String {
    format!(
        "loom/{}-{}/{}",
        slugify(&workstream.title),
        short_id(&workstream.id),
        short_id(session_id)
    )
}

pub fn worktree_path(repo_cwd: &str, workstream: &Workstream, session_id: &str) -> String {
    format!(
        "{}/.loom-worktrees/{}-{}",
        repo_cwd.trim_end_matches('/'),
        short_id(&workstream.id),
        short_id(session_id)
    )
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Runs `argv` locally, or on the SSH host as a quoted remote command.
fn run_on_host(host: &Host, argv: &[&str]) -> Result<Output> {
    if host.kind == HostKind::Ssh {
        let remote = argv.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" ");
        let args = ssh_exec_args(host, &remote).context("missing ssh target")?;
        Command::new("ssh").args(args).output().context("run ssh")
    } else {
        Command::new(argv[0])
            .args(&argv[1..])
            .output()
            .with_context(|| format!("run {}", argv[0]))
    }
}

fn run_ok(host: &Host, argv: &[&str]) -> Result<String> {
    let out = run_on_host(host, argv)?;
    if !out.status.success() {
        bail!(
            "`{}` failed: {}",
            argv.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Creates an isolated worktree for a session (locally or over SSH).
pub fn create_session_worktree(
    host: &Host,
    repo_cwd: &str,
    workstream: &Workstream,
    session_id: &str,
) -> Result<CreatedWorktree> {
    let path = worktree_path(repo_cwd, workstream, session_id);
    let branch = worktree_branch(workstream, session_id);
    let parent = format!("{}/.loom-worktrees", repo_cwd.trim_end_matches('/'));
    run_ok(host, &["mkdir", "-p", &parent])?;
    run_ok(
        host,
        &["git", "-C", repo_cwd, "worktree", "add", "-b", &branch, &path, "HEAD"],
    )
    .context("git worktree add")?;
    Ok(CreatedWorktree { path, branch })
}

/// Reports whether a worktree has uncommitted changes or commits that exist
/// nowhere else, so cleanup can ask before discarding work.
pub fn inspect_session_worktree(host: &Host, worktree_path: &str) -> Result<WorktreeState> {
    let exists = run_on_host(host, &["test", "-d", worktree_path])?.status.success();
    if !exists {
        return Ok(WorktreeState {
            path: worktree_path.into(),
            exists: false,
            branch: None,
            dirty: false,
            unpushed_commits: 0,
        });
    }

    let dirty = !run_ok(host, &["git", "-C", worktree_path, "status", "--porcelain"])?.is_empty();
    let head = run_ok(
        host,
        &["git", "-C", worktree_path, "rev-parse", "--abbrev-ref", "HEAD"],
    )?;
    let branch = (head != "HEAD").then_some(head);

    let unpushed_commits = match &branch {
        Some(b) => {
            let exclude = format!("--exclude={b}");
            run_ok(
                host,
                &[
                    "git", "-C", worktree_path, "rev-list", "--count", "HEAD", "--not", &exclude,
                    "--branches", "--remotes",
                ],
            )?
            .parse()
            .unwrap_or(0)
        }
        None => 0,
    };

    Ok(WorktreeState {
        path: worktree_path.into(),
        exists: true,
        branch,
        dirty,
        unpushed_commits,
    })
}

/// Removes a session worktree and its branch. Without `force`, git refuses
/// to remove dirty worktrees, and an unmerged branch is kept and reported
/// rather than deleted.
pub fn remove_session_worktree(
    host: &Host,
    repo_cwd: &str,
    state: &WorktreeState,
    force: bool,
) -> Result<RemoveOutcome> {
    if !force && !state.is_safe_to_remove() {
        bail!(
            "{} has uncommitted or unpushed work; refusing to remove without force",
            state.path
        );
    }

    if state.exists {
        let mut argv = vec!["git", "-C", repo_cwd, "worktree", "remove"];
        if force {
            argv.push("--force");
        }
        argv.push(&state.path);
        run_ok(host, &argv).context("git worktree remove")?;
    } else {
        let _ = run_on_host(host, &["git", "-C", repo_cwd, "worktree", "prune"]);
    }

    let mut branch_kept = None;
    if let Some(branch) = &state.branch {
        let flag = if force { "-D" } else { "-d" };
        if run_ok(host, &["git", "-C", repo_cwd, "branch", flag, branch]).is_err() {
            branch_kept = Some(branch.clone());
        }
    }

    Ok(RemoveOutcome {
        worktree_removed: state.exists,
        branch_kept,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::local_host;
    use crate::models::WorkstreamStatus;
    use std::path::PathBuf;

    fn workstream(id: &str, title: &str) -> Workstream {
        Workstream {
            id: id.into(),
            title: title.into(),
            ticket_id: None,
            default_host_id: "local".into(),
            default_cwd: "/tmp".into(),
            status: WorkstreamStatus::Active,
            muted: false,
            details: String::new(),
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn branch_names_are_unique_per_workstream_and_stable() {
        let a = workstream("u-1a2b3c4d-xxxx", "Fix tests!");
        let b = workstream("u-9f8e7d6c-xxxx", "Fix tests!");
        assert_eq!(worktree_branch(&a, "s-aaaa1111-bbbb"), "loom/fix-tests-1a2b3c4d/aaaa1111");
        assert_ne!(worktree_branch(&a, "s-1"), worktree_branch(&b, "s-1"));
        assert_eq!(slugify("  ***  "), "workstream");
        assert_eq!(
            worktree_path("/repo/", &a, "s-aaaa1111"),
            "/repo/.loom-worktrees/1a2b3c4d-aaaa1111"
        );
    }

    fn git(dir: &PathBuf, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-C"])
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    fn temp_repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("loom-wt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "init"]);
        dir
    }

    #[test]
    fn clean_worktree_is_removed_with_branch() {
        let repo = temp_repo("clean");
        let host = local_host();
        let u = workstream("u-cleanaaa", "Clean");
        let repo_s = repo.to_str().unwrap();
        let wt = create_session_worktree(&host, repo_s, &u, "s-11112222").unwrap();

        let state = inspect_session_worktree(&host, &wt.path).unwrap();
        assert!(state.exists && !state.dirty);
        assert_eq!(state.unpushed_commits, 0);
        assert_eq!(state.branch.as_deref(), Some(wt.branch.as_str()));
        assert!(state.is_safe_to_remove());

        let outcome = remove_session_worktree(&host, repo_s, &state, false).unwrap();
        assert!(outcome.worktree_removed);
        assert_eq!(outcome.branch_kept, None);
        assert!(!std::path::Path::new(&wt.path).exists());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn dirty_or_unpushed_worktree_requires_force() {
        let repo = temp_repo("dirty");
        let host = local_host();
        let u = workstream("u-dirtyaaa", "Dirty");
        let repo_s = repo.to_str().unwrap();
        let wt = create_session_worktree(&host, repo_s, &u, "s-33334444").unwrap();
        let wt_dir = PathBuf::from(&wt.path);

        std::fs::write(wt_dir.join("b.txt"), "b").unwrap();
        let state = inspect_session_worktree(&host, &wt.path).unwrap();
        assert!(state.dirty);
        assert!(!state.is_safe_to_remove());

        git(&wt_dir, &["add", "."]);
        git(&wt_dir, &["commit", "-qm", "work"]);
        let state = inspect_session_worktree(&host, &wt.path).unwrap();
        assert!(!state.dirty);
        assert_eq!(state.unpushed_commits, 1);

        assert!(remove_session_worktree(&host, repo_s, &state, false).is_err());
        assert!(wt_dir.exists());

        let outcome = remove_session_worktree(&host, repo_s, &state, true).unwrap();
        assert!(outcome.worktree_removed && outcome.branch_kept.is_none());
        assert!(!wt_dir.exists());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn missing_worktree_is_safe() {
        let state = inspect_session_worktree(&local_host(), "/nonexistent/loom/wt").unwrap();
        assert!(!state.exists && state.is_safe_to_remove());
    }
}
