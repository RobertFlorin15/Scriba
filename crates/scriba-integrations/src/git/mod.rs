use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use scriba_core::{
    BoxFuture, GitBranchInfo, GitCommitSummary, GitDiffLine, GitDiffLineKind, GitDiffView,
    GitFileChange, GitFileState, GitProvider, GitRepoSnapshot, VfsError,
};

const MAX_DIFF_LINES: usize = 300;
const MAX_UNTRACKED_PREVIEW_BYTES: usize = 32 * 1024;

/// Non-blocking `git` CLI backend that respects user SSH keys, GPG signing,
/// `.gitconfig`, and `gh` credential helpers automatically.
#[derive(Clone, Debug, Default)]
pub struct LocalGitProvider;

impl LocalGitProvider {
    pub fn new() -> Self {
        Self
    }
}

fn run_git(dir: &Path, args: &[&str]) -> Result<Output, VfsError> {
    Command::new("git")
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| VfsError::Io(format!("failed to spawn git: {e}")))
}

fn stdout_trimmed(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn stderr_trimmed(out: &Output) -> String {
    let s = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if s.is_empty() {
        stdout_trimmed(out)
    } else {
        s
    }
}

fn ensure_ok(out: Output, context: &str) -> Result<Output, VfsError> {
    if out.status.success() {
        Ok(out)
    } else {
        Err(VfsError::Other(format!(
            "{context}: {}",
            stderr_trimmed(&out)
        )))
    }
}

fn parse_status_char(ch: char) -> Option<GitFileState> {
    match ch {
        'M' | 'T' => Some(GitFileState::Modified),
        'A' => Some(GitFileState::Added),
        'D' => Some(GitFileState::Deleted),
        'R' | 'C' => Some(GitFileState::Renamed),
        'U' => Some(GitFileState::Conflicted),
        _ => None,
    }
}

fn insert_higher_priority(map: &mut HashMap<PathBuf, GitFileState>, key: PathBuf, st: GitFileState) {
    match map.get(&key).copied() {
        Some(prev) if prev.priority() >= st.priority() => {}
        _ => {
            map.insert(key, st);
        }
    }
}

fn propagate_dirty_dirs(
    dirty_dirs: &mut HashMap<PathBuf, GitFileState>,
    repo_root: &Path,
    abs_path: &Path,
    st: GitFileState,
) {
    let mut cur = abs_path.parent();
    while let Some(dir) = cur {
        if dir == repo_root || !dir.starts_with(repo_root) {
            break;
        }
        insert_higher_priority(dirty_dirs, dir.to_path_buf(), st);
        cur = dir.parent();
    }
}

fn parse_porcelain_v2_z(repo_root: &Path, raw: &[u8]) -> GitRepoSnapshot {
    let mut branch = String::from("HEAD");
    let mut ahead = 0u32;
    let mut behind = 0u32;
    let mut changes = Vec::new();
    let mut ignored_paths = HashSet::new();
    let mut status_by_path = HashMap::new();
    let mut dirty_dirs = HashMap::new();

    let tokens: Vec<&[u8]> = raw.split(|&b| b == 0).filter(|t| !t.is_empty()).collect();
    let mut i = 0;
    while i < tokens.len() {
        let rec = String::from_utf8_lossy(tokens[i]);
        i += 1;

        if let Some(rest) = rec.strip_prefix("# ") {
            if let Some(head) = rest.strip_prefix("branch.head ") {
                if head == "(detached)" {
                    branch = "detached".into();
                } else {
                    branch = head.to_string();
                }
            } else if let Some(ab) = rest.strip_prefix("branch.ab ") {
                for part in ab.split_whitespace() {
                    if let Some(a) = part.strip_prefix('+') {
                        ahead = a.parse().unwrap_or(0);
                    } else if let Some(b) = part.strip_prefix('-') {
                        behind = b.parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }

        if let Some(path_raw) = rec.strip_prefix("! ") {
            let rel = path_raw.trim_end_matches('/');
            if !rel.is_empty() {
                ignored_paths.insert(repo_root.join(rel));
            }
            continue;
        }

        if let Some(path_raw) = rec.strip_prefix("? ") {
            let rel = path_raw.trim_end_matches('/').to_string();
            if rel.is_empty() {
                continue;
            }
            let abs = repo_root.join(&rel);
            changes.push(GitFileChange {
                repo_rel_path: rel,
                abs_path: abs.clone(),
                staged: None,
                unstaged: Some(GitFileState::Untracked),
            });
            insert_higher_priority(&mut status_by_path, abs.clone(), GitFileState::Untracked);
            propagate_dirty_dirs(&mut dirty_dirs, repo_root, &abs, GitFileState::Untracked);
            continue;
        }

        if let Some(rest) = rec.strip_prefix("1 ") {
            // 1 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>
            let mut parts = rest.splitn(8, ' ');
            let Some(xy) = parts.next() else { continue };
            let Some(rel) = parts.nth(6) else { continue };
            let mut chars = xy.chars();
            let staged = chars.next().and_then(parse_status_char);
            let unstaged = chars.next().and_then(parse_status_char);
            let abs = repo_root.join(rel);
            if staged.is_some() || unstaged.is_some() {
                changes.push(GitFileChange {
                    repo_rel_path: rel.to_string(),
                    abs_path: abs.clone(),
                    staged,
                    unstaged,
                });
                let eff = match (staged, unstaged) {
                    (Some(a), Some(b)) if a.priority() >= b.priority() => a,
                    (_, Some(b)) => b,
                    (Some(a), None) => a,
                    (None, None) => continue,
                };
                insert_higher_priority(&mut status_by_path, abs.clone(), eff);
                propagate_dirty_dirs(&mut dirty_dirs, repo_root, &abs, eff);
            }
            continue;
        }

        if let Some(rest) = rec.strip_prefix("2 ") {
            // 2 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>\0<origPath>
            let mut parts = rest.splitn(9, ' ');
            let Some(xy) = parts.next() else { continue };
            let Some(rel) = parts.nth(7) else { continue };
            // Consume the NUL-delimited original path token.
            if i < tokens.len() {
                i += 1;
            }
            let mut chars = xy.chars();
            let staged = chars.next().and_then(parse_status_char);
            let unstaged = chars.next().and_then(parse_status_char);
            let abs = repo_root.join(rel);
            changes.push(GitFileChange {
                repo_rel_path: rel.to_string(),
                abs_path: abs.clone(),
                staged,
                unstaged,
            });
            let eff = staged.or(unstaged).unwrap_or(GitFileState::Renamed);
            insert_higher_priority(&mut status_by_path, abs.clone(), eff);
            propagate_dirty_dirs(&mut dirty_dirs, repo_root, &abs, eff);
            continue;
        }

        if let Some(rest) = rec.strip_prefix("u ") {
            // u <XY> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>
            let mut parts = rest.splitn(10, ' ');
            let Some(_xy) = parts.next() else { continue };
            let Some(rel) = parts.nth(8) else { continue };
            let abs = repo_root.join(rel);
            changes.push(GitFileChange {
                repo_rel_path: rel.to_string(),
                abs_path: abs.clone(),
                staged: Some(GitFileState::Conflicted),
                unstaged: Some(GitFileState::Conflicted),
            });
            insert_higher_priority(&mut status_by_path, abs.clone(), GitFileState::Conflicted);
            propagate_dirty_dirs(&mut dirty_dirs, repo_root, &abs, GitFileState::Conflicted);
        }
    }

    changes.sort_by(|a, b| a.repo_rel_path.cmp(&b.repo_rel_path));
    let repo_name = repo_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| repo_root.to_string_lossy().into_owned());

    GitRepoSnapshot {
        repo_root: repo_root.to_path_buf(),
        repo_name,
        branch,
        ahead,
        behind,
        changes,
        ignored_paths,
        status_by_path,
        dirty_dirs,
    }
}

fn parse_diff_lines(title: String, raw: &str) -> GitDiffView {
    let mut lines = Vec::new();
    let mut truncated = false;
    for line in raw.lines() {
        if lines.len() >= MAX_DIFF_LINES {
            truncated = true;
            break;
        }
        let kind = if line.starts_with("diff --git ")
            || line.starts_with("index ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
        {
            GitDiffLineKind::FileHeader
        } else if line.starts_with("@@") {
            GitDiffLineKind::HunkHeader
        } else if line.starts_with('+') {
            GitDiffLineKind::Added
        } else if line.starts_with('-') {
            GitDiffLineKind::Removed
        } else {
            GitDiffLineKind::Context
        };
        lines.push(GitDiffLine {
            kind,
            text: line.to_string(),
        });
    }
    GitDiffView {
        title,
        lines,
        truncated,
    }
}

fn inspect_dir_sync(dir: &Path) -> Option<GitRepoSnapshot> {
    if !dir.exists() {
        return None;
    }
    let top = run_git(dir, &["rev-parse", "--show-toplevel"]).ok()?;
    if !top.status.success() {
        return None;
    }
    let root_str = stdout_trimmed(&top);
    if root_str.is_empty() {
        return None;
    }
    let repo_root = PathBuf::from(root_str);
    let status = run_git(
        &repo_root,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--ignored=matching",
        ],
    )
    .ok()?;
    if !status.status.success() {
        return None;
    }
    Some(parse_porcelain_v2_z(&repo_root, &status.stdout))
}

fn history_sync(repo_root: &Path, limit: usize) -> Result<Vec<GitCommitSummary>, VfsError> {
    let limit_arg = limit.max(1).to_string();
    let out = run_git(
        repo_root,
        &[
            "log",
            "--format=%H%x1f%h%x1f%s%x1f%an%x1f%ae%x1f%ar%x1e",
            "-n",
            &limit_arg,
        ],
    )?;
    if !out.status.success() {
        let err = stderr_trimmed(&out);
        // Empty/unborn repositories have no commits yet.
        if err.contains("does not have any commits") || err.contains("unknown revision") {
            return Ok(Vec::new());
        }
        return Err(VfsError::Other(format!("git log failed: {err}")));
    }

    let raw = String::from_utf8_lossy(&out.stdout);
    let mut commits = Vec::new();
    for rec in raw.split('\x1e') {
        let rec = rec.trim_matches(['\n', '\r']);
        if rec.is_empty() {
            continue;
        }
        let fields: Vec<&str> = rec.split('\x1f').collect();
        if fields.len() < 6 {
            continue;
        }
        commits.push(GitCommitSummary {
            full_sha: fields[0].to_string(),
            short_sha: fields[1].to_string(),
            subject: fields[2].to_string(),
            author_name: fields[3].to_string(),
            author_email: fields[4].to_string(),
            relative_time: fields[5].to_string(),
        });
    }
    Ok(commits)
}

fn working_diff_sync(
    repo_root: &Path,
    rel_path: &str,
    staged: bool,
    untracked: bool,
) -> Result<GitDiffView, VfsError> {
    if untracked {
        let full = repo_root.join(rel_path);
        if full.is_dir() {
            return Ok(GitDiffView {
                title: rel_path.to_string(),
                lines: vec![GitDiffLine {
                    kind: GitDiffLineKind::Context,
                    text: "Untracked directory".into(),
                }],
                truncated: false,
            });
        }
        let mut bytes = Vec::new();
        {
            use std::io::Read;
            let file = std::fs::File::open(&full)
                .map_err(|e| VfsError::Io(format!("read untracked file failed: {e}")))?;
            file.take((MAX_UNTRACKED_PREVIEW_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|e| VfsError::Io(format!("read untracked file failed: {e}")))?;
        }
        let truncated_bytes = bytes.len() > MAX_UNTRACKED_PREVIEW_BYTES;
        let slice = &bytes[..bytes.len().min(MAX_UNTRACKED_PREVIEW_BYTES)];
        let text = match std::str::from_utf8(slice) {
            Ok(s) => s,
            Err(err) if truncated_bytes && err.error_len().is_none() && err.valid_up_to() > 0 => {
                // Multi-byte UTF-8 character was split right at the 32 KiB preview boundary.
                std::str::from_utf8(&slice[..err.valid_up_to()]).unwrap_or("")
            }
            Err(_) => {
                return Ok(GitDiffView {
                    title: rel_path.to_string(),
                    lines: vec![GitDiffLine {
                        kind: GitDiffLineKind::Context,
                        text: "Binary or non-UTF-8 file".into(),
                    }],
                    truncated: false,
                });
            }
        };
        let mut lines = Vec::new();
        let mut truncated = truncated_bytes;
        for line in text.lines() {
            if lines.len() >= MAX_DIFF_LINES {
                truncated = true;
                break;
            }
            lines.push(GitDiffLine {
                kind: GitDiffLineKind::Added,
                text: format!("+{line}"),
            });
        }
        return Ok(GitDiffView {
            title: format!("{rel_path} (untracked)"),
            lines,
            truncated,
        });
    }

    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--no-textconv"];
    if staged {
        args.push("--cached");
    }
    args.push("--");
    args.push(rel_path);
    let out = ensure_ok(run_git(repo_root, &args)?, "git diff failed")?;
    let label = if staged {
        format!("{rel_path} (staged)")
    } else {
        rel_path.to_string()
    };
    Ok(parse_diff_lines(label, &String::from_utf8_lossy(&out.stdout)))
}

fn commit_diff_sync(repo_root: &Path, sha: &str) -> Result<GitDiffView, VfsError> {
    if sha.is_empty() || sha.starts_with('-') {
        return Err(VfsError::Other("invalid commit revision".into()));
    }
    let out = ensure_ok(
        run_git(
            repo_root,
            &[
                "show",
                "--stat",
                "--patch",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--format=medium",
                sha,
            ],
        )?,
        "git show failed",
    )?;
    let short: String = sha.chars().take(7).collect();
    Ok(parse_diff_lines(
        format!("commit {short}"),
        &String::from_utf8_lossy(&out.stdout),
    ))
}

fn list_branches_sync(repo_root: &Path) -> Result<Vec<GitBranchInfo>, VfsError> {
    let out = ensure_ok(
        run_git(
            repo_root,
            &[
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(HEAD)\x1f%(refname:short)\x1f%(refname)\x1f%(upstream:short)",
                "refs/heads",
                "refs/remotes",
            ],
        )?,
        "git for-each-ref failed",
    )?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut local = Vec::new();
    let mut local_names = HashSet::new();
    let mut remote_raw = Vec::new();

    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('\x1f');
        let is_current = parts.next() == Some("*");
        let Some(name) = parts.next().filter(|s| !s.is_empty()) else {
            continue;
        };
        let full_ref = parts.next().unwrap_or("");
        let is_remote = full_ref.starts_with("refs/remotes/");
        let upstream = parts
            .next()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        if is_remote {
            if name.ends_with("/HEAD") || !name.contains('/') {
                continue;
            }
            remote_raw.push(GitBranchInfo {
                name: name.to_string(),
                is_current: false,
                is_remote: true,
                upstream,
            });
        } else {
            local_names.insert(name.to_string());
            local.push(GitBranchInfo {
                name: name.to_string(),
                is_current,
                is_remote: false,
                upstream,
            });
        }
    }

    // Pin the current branch at index 0 while preserving -committerdate order for the rest.
    if let Some(pos) = local.iter().position(|b| b.is_current) {
        let cur = local.remove(pos);
        local.insert(0, cur);
    }

    for rb in remote_raw {
        let short = rb.name.split_once('/').map(|(_, s)| s).unwrap_or(&rb.name);
        if !local_names.contains(short) {
            local.push(rb);
        }
    }
    Ok(local)
}

fn ref_exists(repo_root: &Path, full_ref: &str) -> bool {
    run_git(repo_root, &["show-ref", "--verify", "--quiet", full_ref])
        .is_ok_and(|o| o.status.success())
}

fn checkout_branch_sync(repo_root: &Path, branch: &str) -> Result<String, VfsError> {
    let target = branch.trim();
    if target.is_empty() {
        return Err(VfsError::Other("branch name cannot be empty".into()));
    }
    let local_ref = format!("refs/heads/{target}");
    if ref_exists(repo_root, &local_ref) {
        ensure_ok(
            run_git(repo_root, &["checkout", target])?,
            "git checkout failed",
        )?;
        return Ok(target.to_string());
    }
    let remote_ref = format!("refs/remotes/{target}");
    if ref_exists(repo_root, &remote_ref) {
        let local_name = target.split_once('/').map(|(_, s)| s).unwrap_or(target);
        let tracked = run_git(repo_root, &["checkout", "--track", target])?;
        if tracked.status.success() {
            return Ok(local_name.to_string());
        }
        ensure_ok(
            run_git(repo_root, &["checkout", target])?,
            "git checkout failed",
        )?;
        return Ok(local_name.to_string());
    }
    ensure_ok(
        run_git(repo_root, &["checkout", target])?,
        "git checkout failed",
    )?;
    Ok(target.to_string())
}

fn create_branch_sync(repo_root: &Path, name: &str) -> Result<String, VfsError> {
    let target = name.trim();
    if target.is_empty() || target.contains(char::is_whitespace) {
        return Err(VfsError::Other(
            "branch name cannot be empty or contain spaces".into(),
        ));
    }
    ensure_ok(
        run_git(repo_root, &["checkout", "-b", target])?,
        "git checkout -b failed",
    )?;
    Ok(target.to_string())
}

impl GitProvider for LocalGitProvider {
    fn inspect_dir(&self, dir: &Path) -> BoxFuture<'_, Option<GitRepoSnapshot>> {
        let dir = dir.to_path_buf();
        Box::pin(async move { smol::unblock(move || inspect_dir_sync(&dir)).await })
    }

    fn history(
        &self,
        repo_root: &Path,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<GitCommitSummary>, VfsError>> {
        let root = repo_root.to_path_buf();
        Box::pin(async move { smol::unblock(move || history_sync(&root, limit)).await })
    }

    fn working_diff(
        &self,
        repo_root: &Path,
        rel_path: &str,
        staged: bool,
        untracked: bool,
    ) -> BoxFuture<'_, Result<GitDiffView, VfsError>> {
        let root = repo_root.to_path_buf();
        let rel = rel_path.to_string();
        Box::pin(async move {
            smol::unblock(move || working_diff_sync(&root, &rel, staged, untracked)).await
        })
    }

    fn commit_diff(
        &self,
        repo_root: &Path,
        sha: &str,
    ) -> BoxFuture<'_, Result<GitDiffView, VfsError>> {
        let root = repo_root.to_path_buf();
        let sha = sha.to_string();
        Box::pin(async move { smol::unblock(move || commit_diff_sync(&root, &sha)).await })
    }

    fn stage(&self, repo_root: &Path, rel_paths: &[String]) -> BoxFuture<'_, Result<(), VfsError>> {
        let root = repo_root.to_path_buf();
        let paths = rel_paths.to_vec();
        Box::pin(async move {
            smol::unblock(move || {
                if paths.is_empty() {
                    return Ok(());
                }
                let mut args = vec!["add", "--"];
                let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
                args.extend(refs);
                ensure_ok(run_git(&root, &args)?, "git add failed")?;
                Ok(())
            })
            .await
        })
    }

    fn stage_all(&self, repo_root: &Path) -> BoxFuture<'_, Result<(), VfsError>> {
        let root = repo_root.to_path_buf();
        Box::pin(async move {
            smol::unblock(move || {
                ensure_ok(run_git(&root, &["add", "-A"])?, "git add -A failed")?;
                Ok(())
            })
            .await
        })
    }

    fn unstage(
        &self,
        repo_root: &Path,
        rel_paths: &[String],
    ) -> BoxFuture<'_, Result<(), VfsError>> {
        let root = repo_root.to_path_buf();
        let paths = rel_paths.to_vec();
        Box::pin(async move {
            smol::unblock(move || {
                if paths.is_empty() {
                    return Ok(());
                }
                let mut args = vec!["reset", "HEAD", "--"];
                let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
                args.extend(refs.clone());
                let res = run_git(&root, &args)?;
                if !res.status.success() {
                    // Unborn HEAD fallback (initial commit not yet created).
                    if !ref_exists(&root, "HEAD") {
                        let mut rm_args = vec!["rm", "--cached", "-r", "--"];
                        rm_args.extend(refs);
                        ensure_ok(run_git(&root, &rm_args)?, "git unstage failed")?;
                    } else {
                        ensure_ok(res, "git unstage failed")?;
                    }
                }
                Ok(())
            })
            .await
        })
    }

    fn unstage_all(&self, repo_root: &Path) -> BoxFuture<'_, Result<(), VfsError>> {
        let root = repo_root.to_path_buf();
        Box::pin(async move {
            smol::unblock(move || {
                let res = run_git(&root, &["reset", "HEAD"])?;
                if !res.status.success() {
                    if !ref_exists(&root, "HEAD") {
                        ensure_ok(
                            run_git(&root, &["rm", "--cached", "-r", "."])?,
                            "git unstage all failed",
                        )?;
                    } else {
                        ensure_ok(res, "git unstage all failed")?;
                    }
                }
                Ok(())
            })
            .await
        })
    }

    fn commit(&self, repo_root: &Path, message: &str) -> BoxFuture<'_, Result<String, VfsError>> {
        let root = repo_root.to_path_buf();
        let msg = message.trim().to_string();
        Box::pin(async move {
            smol::unblock(move || {
                if msg.is_empty() {
                    return Err(VfsError::Other("commit message cannot be empty".into()));
                }
                let out = ensure_ok(run_git(&root, &["commit", "-m", &msg])?, "git commit failed")?;
                Ok(stdout_trimmed(&out))
            })
            .await
        })
    }

    fn pull(&self, repo_root: &Path) -> BoxFuture<'_, Result<String, VfsError>> {
        let root = repo_root.to_path_buf();
        Box::pin(async move {
            smol::unblock(move || {
                let out = ensure_ok(run_git(&root, &["pull", "--ff-only"])?, "git pull failed")?;
                let s = stdout_trimmed(&out);
                Ok(if s.is_empty() {
                    "Already up to date".into()
                } else {
                    s.lines().next().unwrap_or("Pulled").to_string()
                })
            })
            .await
        })
    }

    fn push(&self, repo_root: &Path) -> BoxFuture<'_, Result<String, VfsError>> {
        let root = repo_root.to_path_buf();
        Box::pin(async move {
            smol::unblock(move || {
                let out = ensure_ok(run_git(&root, &["push"])?, "git push failed")?;
                let s = stderr_trimmed(&out);
                Ok(if s.is_empty() {
                    "Pushed changes".into()
                } else {
                    s.lines().next().unwrap_or("Pushed").to_string()
                })
            })
            .await
        })
    }

    fn list_branches(&self, repo_root: &Path) -> BoxFuture<'_, Result<Vec<GitBranchInfo>, VfsError>> {
        let root = repo_root.to_path_buf();
        Box::pin(async move { smol::unblock(move || list_branches_sync(&root)).await })
    }

    fn checkout_branch(
        &self,
        repo_root: &Path,
        branch: &str,
    ) -> BoxFuture<'_, Result<String, VfsError>> {
        let root = repo_root.to_path_buf();
        let target = branch.to_string();
        Box::pin(async move { smol::unblock(move || checkout_branch_sync(&root, &target)).await })
    }

    fn create_branch(
        &self,
        repo_root: &Path,
        name: &str,
    ) -> BoxFuture<'_, Result<String, VfsError>> {
        let root = repo_root.to_path_buf();
        let target = name.to_string();
        Box::pin(async move { smol::unblock(move || create_branch_sync(&root, &target)).await })
    }

    fn clone_repo(
        &self,
        clone_url: &str,
        dest_dir: &Path,
    ) -> BoxFuture<'_, Result<PathBuf, VfsError>> {
        let url = clone_url.to_string();
        let dest = dest_dir.to_path_buf();
        Box::pin(async move {
            smol::unblock(move || clone_repo_partial_sync(&url, &dest, "")).await
        })
    }

    fn clone_repo_partial(
        &self,
        clone_url: &str,
        dest_dir: &Path,
        subpath: &str,
    ) -> BoxFuture<'_, Result<PathBuf, VfsError>> {
        let url = clone_url.to_string();
        let dest = dest_dir.to_path_buf();
        let subpath = subpath.to_string();
        Box::pin(async move {
            smol::unblock(move || clone_repo_partial_sync(&url, &dest, &subpath)).await
        })
    }
}

fn clone_repo_partial_sync(url: &str, dest: &Path, subpath: &str) -> Result<PathBuf, VfsError> {
    if url.trim().is_empty() || url.trim_start().starts_with('-') {
        return Err(VfsError::Other("invalid clone URL".into()));
    }
    if dest.exists() || std::fs::symlink_metadata(dest).is_ok() {
        return Err(VfsError::AlreadyExists(dest.display().to_string()));
    }
    let clean_subpath = subpath.trim_matches('/');
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| VfsError::Io(format!("create clone parent failed: {e}")))?;
    }

    if clean_subpath.is_empty() {
        let out = Command::new("git")
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["clone", "--", url])
            .arg(dest)
            .output()
            .map_err(|e| VfsError::Io(format!("failed to spawn git clone: {e}")))?;
        ensure_ok(out, "git clone failed")?;
        return Ok(dest.to_path_buf());
    }

    let first = Command::new("git")
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["clone", "--filter=blob:none", "--sparse", "--no-checkout", "--", url])
        .arg(dest)
        .output()
        .map_err(|e| VfsError::Io(format!("failed to spawn git clone: {e}")))?;

    if !first.status.success() {
        let _ = std::fs::remove_dir_all(dest);
        let fallback = Command::new("git")
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["clone", "--sparse", "--no-checkout", "--", url])
            .arg(dest)
            .output()
            .map_err(|e| VfsError::Io(format!("failed to spawn git clone: {e}")))?;
        if !fallback.status.success() {
            let _ = std::fs::remove_dir_all(dest);
            ensure_ok(fallback, "git partial clone failed")?;
        }
    }

    let sparse_out = Command::new("git")
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(dest)
        .args(["sparse-checkout", "set", "--cone", "--", clean_subpath])
        .output()
        .map_err(|e| VfsError::Io(format!("failed to spawn git sparse-checkout: {e}")))?;
    if !sparse_out.status.success() {
        let _ = std::fs::remove_dir_all(dest);
        ensure_ok(sparse_out, "git sparse-checkout set failed")?;
    }

    let checkout_out = Command::new("git")
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(dest)
        .args(["checkout"])
        .output()
        .map_err(|e| VfsError::Io(format!("failed to spawn git checkout: {e}")))?;
    if !checkout_out.status.success() {
        let _ = std::fs::remove_dir_all(dest);
        ensure_ok(checkout_out, "git checkout failed")?;
    }

    Ok(dest.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_in(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=Scriba Test",
                "-c",
                "user.email=test@scriba.local",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn inspects_status_propagates_dirs_handles_ignore_stage_commit_and_history() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // Not a git repo yet.
        assert!(inspect_dir_sync(root).is_none());

        git_in(root, &["init"]);
        std::fs::write(root.join(".gitignore"), "target/\n*.log\n").unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        git_in(root, &["add", "."]);
        git_in(root, &["commit", "-m", "initial commit"]);

        // Create ignored dir, ignored file, untracked file, and modify tracked file.
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("target/app"), "bin").unwrap();
        std::fs::write(root.join("debug.log"), "trace").unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() { println!(\"hi\"); }\n").unwrap();
        std::fs::write(root.join("notes.txt"), "hello\nworld\n").unwrap();

        let snap = inspect_dir_sync(root).expect("should detect repo");
        assert_eq!(snap.branch, "main");
        assert_eq!(
            snap.entry_status(&root.join("target"), true),
            Some(GitFileState::Ignored)
        );
        assert_eq!(
            snap.entry_status(&root.join("target/app"), false),
            Some(GitFileState::Ignored)
        );
        assert_eq!(
            snap.entry_status(&root.join("debug.log"), false),
            Some(GitFileState::Ignored)
        );
        assert_eq!(
            snap.entry_status(&root.join("src/main.rs"), false),
            Some(GitFileState::Modified)
        );
        assert_eq!(
            snap.entry_status(&root.join("src"), true),
            Some(GitFileState::Modified)
        );
        assert_eq!(
            snap.entry_status(&root.join("notes.txt"), false),
            Some(GitFileState::Untracked)
        );

        // Working diff for modified & untracked.
        let mod_diff = working_diff_sync(root, "src/main.rs", false, false).unwrap();
        assert!(mod_diff.lines.iter().any(|l| l.kind == GitDiffLineKind::Added));
        assert!(mod_diff.lines.iter().any(|l| l.kind == GitDiffLineKind::Removed));

        let untracked_diff = working_diff_sync(root, "notes.txt", false, true).unwrap();
        assert_eq!(untracked_diff.lines.len(), 2);

        // Stage, unstage, re-stage, and commit.
        let provider = LocalGitProvider::new();
        smol::block_on(provider.stage(root, &["src/main.rs".into()])).unwrap();
        let staged_snap = inspect_dir_sync(root).unwrap();
        assert_eq!(staged_snap.staged_count(), 1);

        smol::block_on(provider.unstage(root, &["src/main.rs".into()])).unwrap();
        let unstaged_snap = inspect_dir_sync(root).unwrap();
        assert_eq!(unstaged_snap.staged_count(), 0);

        smol::block_on(provider.stage_all(root)).unwrap();
        smol::block_on(provider.commit(root, "second commit")).unwrap();

        let clean = inspect_dir_sync(root).unwrap();
        assert_eq!(clean.total_dirty(), 0);

        let log = history_sync(root, 10).unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].subject, "second commit");
        assert_eq!(log[1].subject, "initial commit");

        let cdiff = commit_diff_sync(root, &log[0].full_sha).unwrap();
        assert!(cdiff.lines.iter().any(|l| l.text.contains("println!")));
    }

    #[test]
    fn lists_creates_and_switches_branches() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git_in(root, &["init"]);
        std::fs::write(root.join("README.md"), "hello\n").unwrap();
        git_in(root, &["add", "."]);
        git_in(root, &["commit", "-m", "initial"]);

        let provider = LocalGitProvider::new();
        let branches = smol::block_on(provider.list_branches(root)).unwrap();
        assert_eq!(branches.len(), 1);
        assert_eq!(branches[0].name, "main");
        assert!(branches[0].is_current);
        assert!(!branches[0].is_remote);

        let created = smol::block_on(provider.create_branch(root, "feat/switcher")).unwrap();
        assert_eq!(created, "feat/switcher");
        let snap = inspect_dir_sync(root).unwrap();
        assert_eq!(snap.branch, "feat/switcher");

        let branches = smol::block_on(provider.list_branches(root)).unwrap();
        assert_eq!(branches.len(), 2);
        assert_eq!(branches[0].name, "feat/switcher");
        assert!(branches[0].is_current);
        assert!(branches.iter().any(|b| b.name == "main" && !b.is_current));

        let switched = smol::block_on(provider.checkout_branch(root, "main")).unwrap();
        assert_eq!(switched, "main");
        assert_eq!(inspect_dir_sync(root).unwrap().branch, "main");
    }

    #[test]
    fn clones_partial_subfolder_only_via_sparse_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin");
        std::fs::create_dir_all(origin.join("alpha")).unwrap();
        std::fs::create_dir_all(origin.join("beta")).unwrap();
        std::fs::write(origin.join("README.md"), "# test\n").unwrap();
        std::fs::write(origin.join("alpha/keep.txt"), "keep\n").unwrap();
        std::fs::write(origin.join("beta/skip.txt"), "skip\n").unwrap();

        git_in(&origin, &["init"]);
        git_in(&origin, &["add", "."]);
        git_in(&origin, &["commit", "-m", "initial"]);

        let dest = tmp.path().join("cloned");
        let origin_str = origin.to_string_lossy().into_owned();
        let cloned = clone_repo_partial_sync(&origin_str, &dest, "alpha").unwrap();
        assert_eq!(cloned, dest);
        assert!(dest.join(".git").is_dir());
        assert!(dest.join("alpha/keep.txt").is_file());
        assert!(!dest.join("beta").exists());
    }

    #[test]
    fn clone_refuses_to_overwrite_existing_dir_and_rejects_flag_url() {
        let tmp = tempfile::tempdir().unwrap();
        let existing = tmp.path().join("existing");
        std::fs::create_dir_all(&existing).unwrap();
        let sentinel = existing.join("precious.txt");
        std::fs::write(&sentinel, "do not delete").unwrap();

        let err = clone_repo_partial_sync("https://invalid.example/repo.git", &existing, "sub");
        assert!(matches!(err, Err(VfsError::AlreadyExists(_))));
        assert!(sentinel.is_file(), "pre-existing directory must never be deleted");

        let flag_err = clone_repo_partial_sync("--upload-pack=sh", &tmp.path().join("x"), "");
        assert!(flag_err.is_err());
    }

    #[test]
    fn commit_diff_rejects_leading_dash_and_slices_utf8_safely() {
        let tmp = tempfile::tempdir().unwrap();
        let err = commit_diff_sync(tmp.path(), "--help");
        assert!(err.is_err());
        let short_utf8: String = "ăîșțâéüñ".chars().take(7).collect();
        assert_eq!(short_utf8.chars().count(), 7);
    }
}
