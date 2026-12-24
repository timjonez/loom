//! Directory listing on a host (locally or over SSH), for browsing to a
//! working directory on machines the native file picker can't see.

use crate::hosts::ssh_exec_args;
use crate::models::{Host, HostKind};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    /// Has a `.git` entry (a repo root or worktree).
    pub is_repo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirListing {
    /// Absolute, resolved path that was listed.
    pub path: String,
    /// Subdirectories, visible ones first, each group sorted.
    pub dirs: Vec<DirEntry>,
}

/// Splits a typed path into the directory to list and the trailing partial
/// name that filters it: `~/src/lo` → (`~/src/`, `lo`).
pub fn split_query(query: &str) -> (&str, &str) {
    if query == "~" {
        return (query, "");
    }
    match query.rfind('/') {
        Some(i) => query.split_at(i + 1),
        None => ("", query),
    }
}

/// Cache key for listing the directory part of a query: trailing slashes
/// dropped (except for `/`), so `~/src/` and `~/src` share a listing.
pub fn listing_key(base: &str) -> String {
    let base = base.trim();
    let trimmed = base.trim_end_matches('/');
    if trimmed.is_empty() && base.starts_with('/') { "/".into() } else { trimmed.into() }
}

/// Entries matching `partial`, case-insensitively: prefix matches first, then
/// substring matches, each in listing order. Hidden entries only appear when
/// `show_hidden` is set or the partial itself starts with a dot.
pub fn match_entries<'a>(dirs: &'a [DirEntry], partial: &str, show_hidden: bool) -> Vec<&'a DirEntry> {
    let q = partial.to_lowercase();
    let hidden_ok = show_hidden || q.starts_with('.');
    let candidates = dirs.iter().filter(|d| hidden_ok || !d.name.starts_with('.'));
    let (mut prefix, mut inner) = (Vec::new(), Vec::new());
    for d in candidates {
        let name = d.name.to_lowercase();
        if name.starts_with(&q) {
            prefix.push(d);
        } else if name.contains(&q) {
            inner.push(d);
        }
    }
    prefix.extend(inner);
    prefix
}

/// Parent of an absolute path (`/a/b` → `/a`, `/a` → `/`); `None` at the root.
pub fn parent_dir(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        Some(0) => Some("/".into()),
        Some(i) => Some(trimmed[..i].into()),
        None => None,
    }
}

/// Joins a child directory name onto an absolute path.
pub fn join_dir(path: &str, name: &str) -> String {
    format!("{}/{}", path.trim_end_matches('/'), name)
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The `cd` target for `path`: empty means home, and a leading `~` expands to
/// `$HOME` (everything else is quoted literally).
fn cd_target(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() || path == "~" {
        return "\"$HOME\"".into();
    }
    match path.strip_prefix("~/") {
        Some(rest) => format!("\"$HOME\"/{}", shell_quote(rest)),
        None => shell_quote(path),
    }
}

/// POSIX `sh` script printing the resolved directory, then one subdirectory
/// per line as `g name` (has `.git`) or `d name`.
fn list_script(path: &str) -> String {
    format!(
        "cd -- {} || exit 3; pwd -P; for f in * .*; do \
         case \"$f\" in .|..) continue;; esac; \
         [ -d \"$f\" ] || continue; \
         if [ -e \"$f/.git\" ]; then t=g; else t=d; fi; \
         printf '%s %s\\n' \"$t\" \"$f\"; done; exit 0",
        cd_target(path)
    )
}

/// The script wrapped for SSH, which hands commands to the remote login shell
/// (possibly fish or zsh): always run it under POSIX `sh`.
fn remote_command(script: &str) -> String {
    format!("sh -c {}", shell_quote(script))
}

fn parse_listing(stdout: &str) -> Result<DirListing> {
    let mut lines = stdout.lines();
    let path = lines
        .next()
        .map(str::trim)
        .filter(|p| p.starts_with('/'))
        .context("directory listing returned no path")?
        .to_string();
    let (mut hidden, mut visible): (Vec<DirEntry>, Vec<DirEntry>) = lines
        .filter_map(|l| {
            let (kind, name) = l.split_once(' ')?;
            (!name.is_empty()).then(|| DirEntry { name: name.into(), is_repo: kind == "g" })
        })
        .partition(|d| d.name.starts_with('.'));
    visible.sort_by_key(|d| d.name.to_lowercase());
    hidden.sort_by_key(|d| d.name.to_lowercase());
    visible.extend(hidden);
    Ok(DirListing { path, dirs: visible })
}

/// Lists the subdirectories of `path` on `host`. An empty path lists home.
pub fn list_dirs(host: &Host, path: &str) -> Result<DirListing> {
    let script = list_script(path);
    let out = if host.kind == HostKind::Ssh {
        let args = ssh_exec_args(host, &remote_command(&script)).context("missing ssh target")?;
        Command::new("ssh").args(args).output().context("run ssh")?
    } else {
        Command::new("sh").arg("-c").arg(&script).output().context("run sh")?
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if out.status.code() == Some(3) {
            bail!("Can't open {}: {}", path.trim(), stderr.rsplit(": ").next().unwrap_or(&stderr));
        }
        bail!("Listing failed: {}", if stderr.is_empty() { "unknown error".into() } else { stderr });
    }
    parse_listing(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::local_host;

    #[test]
    fn parent_and_join() {
        assert_eq!(parent_dir("/a/b/"), Some("/a".into()));
        assert_eq!(parent_dir("/a"), Some("/".into()));
        assert_eq!(parent_dir("/"), None);
        assert_eq!(join_dir("/", "etc"), "/etc");
        assert_eq!(join_dir("/home/tim", "src"), "/home/tim/src");
    }

    #[test]
    fn cd_target_expands_home_and_quotes() {
        assert_eq!(cd_target(""), "\"$HOME\"");
        assert_eq!(cd_target("~/my dir"), "\"$HOME\"/'my dir'");
        assert_eq!(cd_target("/it's"), "'/it'\\''s'");
    }

    fn names(dirs: &[DirEntry]) -> Vec<&str> {
        dirs.iter().map(|d| d.name.as_str()).collect()
    }

    #[test]
    fn parses_and_sorts_hidden_last() {
        let l = parse_listing("/home/x\nd .config\ng Zeta\nd alpha\nd my dir\n").unwrap();
        assert_eq!(l.path, "/home/x");
        assert_eq!(names(&l.dirs), vec!["alpha", "my dir", "Zeta", ".config"]);
        assert!(l.dirs.iter().find(|d| d.name == "Zeta").unwrap().is_repo);
        assert!(!l.dirs[0].is_repo);
        assert!(parse_listing("").is_err());
    }

    #[test]
    fn splits_queries() {
        assert_eq!(split_query("~/src/lo"), ("~/src/", "lo"));
        assert_eq!(split_query("/home/"), ("/home/", ""));
        assert_eq!(split_query("/"), ("/", ""));
        assert_eq!(split_query("~"), ("~", ""));
        assert_eq!(split_query("proj"), ("", "proj"));
        assert_eq!(listing_key("~/src/"), "~/src");
        assert_eq!(listing_key("/"), "/");
        assert_eq!(listing_key(""), "");
    }

    #[test]
    fn matches_prefix_first_and_hides_dotdirs() {
        let dirs: Vec<DirEntry> = ["builder", "loom", "loom-worktrees", "bloom", ".lo"]
            .into_iter()
            .map(|n| DirEntry { name: n.into(), is_repo: false })
            .collect();
        let m = |q, h| match_entries(&dirs, q, h).into_iter().map(|d| d.name.as_str()).collect::<Vec<_>>();
        assert_eq!(m("LO", false), vec!["loom", "loom-worktrees", "bloom"]);
        assert_eq!(m("lo", true), vec!["loom", "loom-worktrees", "bloom", ".lo"]);
        assert_eq!(m(".", false), vec![".lo"]);
        assert_eq!(m("", false).len(), 4);
    }

    #[test]
    fn remote_command_runs_under_any_shell() {
        let dir = std::env::temp_dir().join(format!("loom-dirs-remote-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("it's here")).unwrap();
        let cmd = remote_command(&list_script(dir.to_str().unwrap()));
        // What the remote login shell would receive as its command string.
        for shell in ["sh", "bash", "zsh", "fish"] {
            let Ok(out) = Command::new(shell).arg("-c").arg(&cmd).output() else {
                continue; // shell not installed here
            };
            assert!(out.status.success(), "{shell}: {}", String::from_utf8_lossy(&out.stderr));
            let l = parse_listing(&String::from_utf8_lossy(&out.stdout)).unwrap();
            assert_eq!(names(&l.dirs), vec!["it's here"], "{shell}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lists_local_directories_only() {
        let root = std::env::temp_dir().join(format!("loom-dirs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("b dir")).unwrap();
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::create_dir_all(root.join("a/.git")).unwrap();
        std::fs::write(root.join("file.txt"), "x").unwrap();

        let l = list_dirs(&local_host(), root.to_str().unwrap()).unwrap();
        assert_eq!(names(&l.dirs), vec!["a", "b dir", ".hidden"]);
        assert!(l.dirs[0].is_repo && !l.dirs[1].is_repo);
        assert!(l.path.ends_with(&format!("loom-dirs-{}", std::process::id())));

        let err = list_dirs(&local_host(), root.join("nope").to_str().unwrap()).unwrap_err();
        assert!(format!("{err}").contains("Can't open"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
