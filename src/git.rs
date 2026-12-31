use crate::model::Snapshot;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde::Serialize;
use std::fs;
use std::io::Cursor;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

pub fn resolve_remote(repo: &str) -> Result<String, String> {
    let repo = repo.trim();
    if repo.is_empty() {
        return Err("Git 仓库未配置（格式 owner/repo，或完整 Git URL / 本地仓库路径）".to_string());
    }
    if repo.starts_with("http://")
        || repo.starts_with("https://")
        || repo.starts_with("file://")
        || repo.starts_with("ssh://")
        || repo.starts_with("git://")
        || repo.starts_with("git@")
        || is_scp_like(repo)
        || Path::new(repo).is_absolute()
    {
        return Ok(repo.to_string());
    }
    Ok(format!("https://github.com/{repo}.git"))
}

/// `user@host:path` style SSH remotes.
fn is_scp_like(repo: &str) -> bool {
    !repo.contains("://")
        && !Path::new(repo).is_absolute()
        && repo.contains('@')
        && repo.contains(':')
        && !repo.contains(' ')
}

/// Only github.com gets the stored PAT. Other hosts must use Git Credential Manager or SSH,
/// so a GitHub token can never leak to an arbitrary remote.
pub fn is_github_remote(remote: &str) -> bool {
    let rest = if let Some(r) = remote.strip_prefix("https://") {
        r
    } else if let Some(r) = remote.strip_prefix("http://") {
        r
    } else if let Some(r) = remote.strip_prefix("ssh://") {
        r
    } else if let Some(r) = remote.strip_prefix("git@") {
        r
    } else {
        return false;
    };
    let host = rest
        .split(['/', ':'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let host = host.rsplit('@').next().unwrap_or(&host);
    host == "github.com" || host == "www.github.com"
}

/// Turn raw git stderr into a short, actionable Chinese message.
pub fn explain_git_error(stderr: &str) -> String {
    let lower = stderr.to_lowercase();
    let hint = if lower.contains("could not resolve host")
        || lower.contains("failed to connect")
        || lower.contains("timed out")
        || lower.contains("network is unreachable")
        || lower.contains("unable to access")
        || lower.contains("connection refused")
    {
        "网络无法连接远端，请检查网络/代理后重试"
    } else if lower.contains("authentication failed")
        || lower.contains("invalid username or password")
        || lower.contains("terminal prompts disabled")
        || lower.contains("could not read username")
        || lower.contains("could not read password")
        || lower.contains("http basic: access denied")
        || lower.contains("returned error: 401")
    {
        "认证失败：GitHub 请检查访问令牌；其他托管平台请配置 Git 凭据管理器或使用 SSH 密钥"
    } else if lower.contains("repository not found")
        || lower.contains("does not appear to be a git repository")
        || lower.contains("returned error: 404")
    {
        "仓库不存在或地址有误（私有仓库还需要相应权限）"
    } else if lower.contains("permission denied (publickey)")
        || lower.contains("host key verification failed")
    {
        "SSH 认证失败：请确认 SSH 密钥已加入 ssh-agent 并已添加到托管平台"
    } else if lower.contains("permission to")
        || lower.contains("403")
        || lower.contains("write access to repository not granted")
    {
        "权限不足：当前凭据没有该仓库的写入权限"
    } else {
        return stderr.trim().to_string();
    };
    format!("{hint}（{}）", stderr.trim())
}

#[derive(Clone, Debug)]
pub struct GitBackend {
    pub repo_dir: PathBuf,
    pub remote: String,
    pub token: String,
    pub branch: String,
}

#[derive(Clone, Debug)]
pub struct TreeEntry {
    pub path: String,
    pub blob: String,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct CommitTime {
    pub sha: String,
    pub epoch: i64,
    pub subject: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiffEntry {
    pub status: String,
    pub path: String,
}

#[derive(Clone, Debug)]
pub struct CommitInfo {
    pub tree: String,
    pub author_name: String,
    pub author_email: String,
    pub author_date: String,
    pub committer_name: String,
    pub committer_email: String,
    pub committer_date: String,
    pub message: String,
}

impl GitBackend {
    pub fn new(repo_dir: PathBuf, remote: &str, token: &str, branch: &str) -> Result<Self, String> {
        Ok(Self {
            repo_dir,
            remote: resolve_remote(remote)?,
            token: token.trim().to_string(),
            branch: if branch.trim().is_empty() {
                "main".to_string()
            } else {
                branch.trim().to_string()
            },
        })
    }

    fn cred(&self) -> String {
        B64.encode(format!("x-access-token:{}", self.token))
    }

    fn prepare_command(&self) -> Command {
        let mut cmd = Command::new("git");
        cmd.current_dir(&self.repo_dir);
        cmd.env("GIT_TERMINAL_PROMPT", "0");
        if !self.token.is_empty() && is_github_remote(&self.remote) {
            // Pass the auth header through git environment config so it never appears in argv
            // (visible to other local processes).
            cmd.env("GIT_CONFIG_COUNT", "1");
            cmd.env("GIT_CONFIG_KEY_0", "http.extraheader");
            cmd.env(
                "GIT_CONFIG_VALUE_0",
                format!("AUTHORIZATION: basic {}", self.cred()),
            );
        }
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }

    fn run_env(
        &self,
        args: &[String],
        envs: &[(&str, String)],
        check: bool,
    ) -> Result<Output, String> {
        let mut cmd = self.prepare_command();
        for (key, value) in envs {
            cmd.env(key, value);
        }
        cmd.args(args);
        let out = cmd
            .output()
            .map_err(|e| format!("无法启动 git（请确认已安装 Git for Windows）：{e}"))?;
        if check && !out.status.success() {
            let mut stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if !self.token.is_empty() {
                let cred = self.cred();
                stderr = stderr.replace(&cred, "<redacted>");
            }
            return Err(format!(
                "git {} 失败：{}",
                args.join(" "),
                explain_git_error(&stderr)
            ));
        }
        Ok(out)
    }

    fn run(&self, args: &[String], check: bool) -> Result<Output, String> {
        self.run_env(args, &[], check)
    }

    pub fn ensure_init(&self) -> Result<(), String> {
        fs::create_dir_all(&self.repo_dir).map_err(|e| format!("创建仓库目录失败：{e}"))?;
        if !self.repo_dir.join(".git").exists() {
            self.run(&["init".into(), "-b".into(), self.branch.clone()], true)?;
            self.run(&["config".into(), "user.name".into(), "Ludus".into()], true)?;
            self.run(
                &["config".into(), "user.email".into(), "ludus@local".into()],
                true,
            )?;
            self.run(
                &[
                    "remote".into(),
                    "add".into(),
                    "origin".into(),
                    self.remote.clone(),
                ],
                true,
            )?;
        } else {
            self.run(
                &[
                    "remote".into(),
                    "set-url".into(),
                    "origin".into(),
                    self.remote.clone(),
                ],
                true,
            )?;
        }
        Ok(())
    }

    fn trim_out(out: &Output) -> Option<String> {
        let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if value.is_empty() {
            None
        } else {
            Some(value)
        }
    }

    pub fn remote_head(&self) -> Result<Option<String>, String> {
        let out = self.run(
            &[
                "rev-parse".into(),
                "--verify".into(),
                format!("refs/remotes/origin/{}", self.branch),
            ],
            false,
        )?;
        if out.status.success() {
            Ok(Self::trim_out(&out))
        } else {
            Ok(None)
        }
    }

    pub fn local_head(&self) -> Result<Option<String>, String> {
        let out = self.run(
            &["rev-parse".into(), "--verify".into(), "HEAD".into()],
            false,
        )?;
        if out.status.success() {
            Ok(Self::trim_out(&out))
        } else {
            Ok(None)
        }
    }

    pub fn fetch(&self) -> Result<Option<String>, String> {
        let args = vec![
            "fetch".to_string(),
            "origin".to_string(),
            format!(
                "+refs/heads/{}:refs/remotes/origin/{}",
                self.branch, self.branch
            ),
        ];
        let out = self.run(&args, false)?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).to_lowercase();
            if err.contains("couldn't find remote ref") {
                return Ok(None);
            }
            let mut stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if !self.token.is_empty() {
                stderr = stderr.replace(&self.cred(), "<redacted>");
            }
            return Err(format!("git fetch 失败：{stderr}"));
        }
        self.remote_head()
    }

    pub fn unpushed_count(&self) -> Result<i64, String> {
        if self.remote_head()?.is_none() {
            return Ok(if self.local_head()?.is_some() { 1 } else { 0 });
        }
        let out = self.run(
            &[
                "rev-list".into(),
                "--count".into(),
                format!("origin/{}..HEAD", self.branch),
            ],
            true,
        )?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok(text.parse::<i64>().unwrap_or(0))
    }

    pub fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
        self.run(
            &[
                "merge-base".into(),
                "--is-ancestor".into(),
                ancestor.into(),
                descendant.into(),
            ],
            false,
        )
        .map(|o| o.status.success())
        .unwrap_or(false)
    }

    pub fn add(&self, paths: &[String]) -> Result<(), String> {
        let mut args = vec!["add".to_string(), "-A".to_string(), "--".to_string()];
        args.extend(paths.iter().cloned());
        self.run(&args, true)?;
        Ok(())
    }

    pub fn commit(&self, message: &str) -> Result<Option<String>, String> {
        let diff = self.run(&["diff".into(), "--cached".into(), "--quiet".into()], false)?;
        if diff.status.success() {
            return Ok(None);
        }
        self.run(&["commit".into(), "-m".into(), message.to_string()], true)?;
        self.local_head()
    }

    pub fn has_staged_changes(&self, paths: &[String]) -> Result<bool, String> {
        let mut args = vec![
            "diff".to_string(),
            "--cached".to_string(),
            "--quiet".to_string(),
            "--".to_string(),
        ];
        args.extend(paths.iter().cloned());
        let out = self.run(&args, false)?;
        if out.status.success() {
            Ok(false)
        } else if out.status.code() == Some(1) {
            Ok(true)
        } else {
            Err(format!(
                "git diff 失败：{}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }

    pub fn push(&self) -> Result<(), String> {
        self.run(
            &[
                "push".into(),
                "origin".into(),
                format!("HEAD:refs/heads/{}", self.branch),
            ],
            true,
        )?;
        Ok(())
    }

    pub fn push_commit_with_lease(
        &self,
        commit: &str,
        expected_remote: &str,
    ) -> Result<(), String> {
        let args = vec![
            "push".to_string(),
            format!(
                "--force-with-lease=refs/heads/{}:{}",
                self.branch, expected_remote
            ),
            "origin".to_string(),
            format!("{commit}:refs/heads/{}", self.branch),
        ];
        self.run(&args, true)?;
        Ok(())
    }

    pub fn reset_soft(&self, rev: &str) -> Result<(), String> {
        self.run(&["reset".into(), "--soft".into(), rev.to_string()], true)?;
        Ok(())
    }

    pub fn update_remote_tracking(&self, rev: &str) -> Result<(), String> {
        self.run(
            &[
                "update-ref".into(),
                format!("refs/remotes/origin/{}", self.branch),
                rev.to_string(),
            ],
            true,
        )?;
        Ok(())
    }

    pub fn reset_hard(&self, rev: &str) -> Result<(), String> {
        self.run(&["reset".into(), "--hard".into(), rev.to_string()], true)?;
        Ok(())
    }

    pub fn rev_list(&self, rev: &str) -> Result<Vec<String>, String> {
        let out = self.run(
            &["rev-list".into(), "--first-parent".into(), rev.to_string()],
            true,
        )?;
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect())
    }

    pub fn commit_info(&self, rev: &str) -> Result<CommitInfo, String> {
        let out = self.run(
            &[
                "show".to_string(),
                "-s".to_string(),
                "--format=%T%x1f%an%x1f%ae%x1f%aI%x1f%cn%x1f%ce%x1f%cI%x1f%B".to_string(),
                rev.to_string(),
            ],
            true,
        )?;
        let text = String::from_utf8_lossy(&out.stdout);
        let parts: Vec<&str> = text.splitn(8, '\u{1f}').collect();
        if parts.len() != 8 {
            return Err("无法解析提交信息".to_string());
        }
        Ok(CommitInfo {
            tree: parts[0].to_string(),
            author_name: parts[1].to_string(),
            author_email: parts[2].to_string(),
            author_date: parts[3].to_string(),
            committer_name: parts[4].to_string(),
            committer_email: parts[5].to_string(),
            committer_date: parts[6].to_string(),
            message: parts[7].trim_end_matches(['\r', '\n']).to_string(),
        })
    }

    pub fn commit_tree(&self, info: &CommitInfo, parent: Option<&str>) -> Result<String, String> {
        let mut args = vec![
            "commit-tree".to_string(),
            info.tree.clone(),
            "-m".to_string(),
            info.message.clone(),
        ];
        if let Some(parent) = parent {
            args.push("-p".to_string());
            args.push(parent.to_string());
        }
        let envs = vec![
            ("GIT_AUTHOR_NAME", info.author_name.clone()),
            ("GIT_AUTHOR_EMAIL", info.author_email.clone()),
            ("GIT_AUTHOR_DATE", info.author_date.clone()),
            ("GIT_COMMITTER_NAME", info.committer_name.clone()),
            ("GIT_COMMITTER_EMAIL", info.committer_email.clone()),
            ("GIT_COMMITTER_DATE", info.committer_date.clone()),
        ];
        let out = self.run_env(&args, &envs, true)?;
        let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if sha.is_empty() {
            Err("git commit-tree 未返回提交".to_string())
        } else {
            Ok(sha)
        }
    }

    pub fn tree_of(&self, rev: &str) -> Result<String, String> {
        let out = self.run(&["rev-parse".into(), format!("{rev}^{{tree}}")], true)?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// First-parent commits with committer timestamps, newest first.
    pub fn log_times(&self, rev: &str) -> Result<Vec<CommitTime>, String> {
        let out = self.run(
            &[
                "log".into(),
                "--first-parent".into(),
                "--format=%H%x1f%ct%x1f%s".into(),
                rev.to_string(),
            ],
            true,
        )?;
        let text = String::from_utf8_lossy(&out.stdout);
        let mut rows = Vec::new();
        for line in text.lines() {
            let parts: Vec<&str> = line.split('\u{1f}').collect();
            if parts.len() == 3 {
                rows.push(CommitTime {
                    sha: parts[0].to_string(),
                    epoch: parts[1].trim().parse::<i64>().unwrap_or(0),
                    subject: parts[2].to_string(),
                });
            }
        }
        Ok(rows)
    }

    /// Full repository integrity check (checks object hashes and connectivity).
    pub fn fsck(&self) -> Result<(), String> {
        let out = self.run(
            &["fsck".into(), "--full".into(), "--no-progress".into()],
            false,
        )?;
        if out.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(format!("git fsck 失败：{stderr}"))
    }

    /// Blob entries below a repository path (sizes come from `ls-tree -l`).
    pub fn tree_entries(&self, rev: &str, path_prefix: &str) -> Result<Vec<TreeEntry>, String> {
        let out = self.run(
            &[
                "ls-tree".into(),
                "-r".into(),
                "-l".into(),
                "-z".into(),
                rev.to_string(),
                "--".into(),
                path_prefix.to_string(),
            ],
            true,
        )?;
        let raw = String::from_utf8_lossy(&out.stdout);
        let prefix = format!("{}/", path_prefix.trim_end_matches('/'));
        let mut rows = Vec::new();
        for record in raw.split('\0') {
            if record.is_empty() {
                continue;
            }
            let (meta, path) = match record.split_once('\t') {
                Some(pair) => pair,
                None => continue,
            };
            let parts: Vec<&str> = meta.split_whitespace().collect();
            if parts.len() < 4 || parts[1] != "blob" {
                continue;
            }
            let rel = path.strip_prefix(&prefix).unwrap_or(path).to_string();
            rows.push(TreeEntry {
                path: rel,
                blob: parts[2].to_string(),
                size: parts[3].parse::<u64>().unwrap_or(0),
            });
        }
        Ok(rows)
    }

    /// Name-status diff between two commits, optionally limited to a path.
    pub fn diff_entries(
        &self,
        from: &str,
        to: &str,
        path_prefix: Option<&str>,
    ) -> Result<Vec<DiffEntry>, String> {
        let mut args: Vec<String> = vec![
            "diff".into(),
            "--name-status".into(),
            "-z".into(),
            "--find-renames".into(),
            from.to_string(),
            to.to_string(),
        ];
        if let Some(path) = path_prefix {
            args.push("--".into());
            args.push(path.to_string());
        }
        let out = self.run(&args, true)?;
        let raw = String::from_utf8_lossy(&out.stdout);
        let tokens: Vec<&str> = raw.split('\0').filter(|s| !s.is_empty()).collect();
        let mut rows = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            let code = tokens[i];
            i += 1;
            let label = match code.chars().next().unwrap_or('M') {
                'A' => "新增",
                'D' => "删除",
                'R' => "重命名",
                'C' => "复制",
                'T' => "类型变更",
                _ => "修改",
            };
            if code.starts_with('R') || code.starts_with('C') {
                if i + 1 >= tokens.len() {
                    break;
                }
                let old = tokens[i];
                let new = tokens[i + 1];
                i += 2;
                rows.push(DiffEntry {
                    status: label.to_string(),
                    path: format!("{old} → {new}"),
                });
            } else {
                if i >= tokens.len() {
                    break;
                }
                rows.push(DiffEntry {
                    status: label.to_string(),
                    path: tokens[i].to_string(),
                });
                i += 1;
            }
        }
        Ok(rows)
    }

    pub fn gc_now(&self) -> Result<(), String> {
        let _ = self.run(
            &[
                "reflog".into(),
                "expire".into(),
                "--expire=now".into(),
                "--all".into(),
            ],
            false,
        );
        self.run(&["gc".into(), "--prune=now".into()], true)?;
        Ok(())
    }

    pub fn log(
        &self,
        rev: &str,
        path: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Snapshot>, String> {
        let mut args = vec![
            "log".to_string(),
            "--format=%H%x1f%ci%x1f%s".to_string(),
            "-n".to_string(),
            limit.to_string(),
            rev.to_string(),
        ];
        if let Some(p) = path {
            args.push("--".to_string());
            args.push(p.to_string());
        }
        let out = self.run(&args, true)?;
        let text = String::from_utf8_lossy(&out.stdout);
        let mut rows = Vec::new();
        for line in text.lines() {
            let parts: Vec<&str> = line.split('\u{1f}').collect();
            if parts.len() == 3 {
                rows.push(Snapshot::new(
                    parts[0].to_string(),
                    parts[1].to_string(),
                    parts[2].to_string(),
                ));
            }
        }
        Ok(rows)
    }

    pub fn remote_tree_paths(&self, rev: &str) -> Result<Vec<String>, String> {
        let out = self.run(
            &[
                "ls-tree".into(),
                "-r".into(),
                "-z".into(),
                "--name-only".into(),
                rev.to_string(),
            ],
            true,
        )?;
        let raw = String::from_utf8_lossy(&out.stdout);
        Ok(raw
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect())
    }

    pub fn show_file(&self, rev: &str, path: &str) -> Option<String> {
        let out = self
            .run(&["show".into(), format!("{rev}:{path}")], false)
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).to_string())
    }

    pub fn last_commit_for_path(&self, rev: &str, path: &str) -> String {
        let args = vec![
            "log".to_string(),
            "-1".to_string(),
            "--format=%H".to_string(),
            rev.to_string(),
            "--".to_string(),
            path.to_string(),
        ];
        self.run(&args, false)
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    }

    pub fn last_commit_date_for_path(&self, rev: &str, path: &str) -> String {
        let args = vec![
            "log".to_string(),
            "-1".to_string(),
            "--format=%cI".to_string(),
            rev.to_string(),
            "--".to_string(),
            path.to_string(),
        ];
        self.run(&args, false)
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    }

    pub fn export_tree(&self, commit: &str, path: &str, dest: &Path) -> Result<(), String> {
        fs::create_dir_all(dest).map_err(|e| format!("创建解压目录失败：{e}"))?;
        let out = self.run(
            &["archive".into(), commit.to_string(), path.to_string()],
            true,
        )?;
        let mut archive = tar::Archive::new(Cursor::new(out.stdout));
        let entries = archive
            .entries()
            .map_err(|e| format!("读取归档失败：{e}"))?;
        for entry in entries {
            let mut entry = entry.map_err(|e| format!("读取归档条目失败：{e}"))?;
            let entry_path = entry
                .path()
                .map_err(|e| format!("归档路径无效：{e}"))?
                .into_owned();
            if entry_path.components().any(|c| {
                matches!(
                    c,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            }) {
                return Err("归档包含不安全路径".to_string());
            }
            let unpacked = entry
                .unpack_in(dest)
                .map_err(|e| format!("解压归档失败：{e}"))?;
            if !unpacked {
                return Err("归档包含不安全路径".to_string());
            }
        }
        Ok(())
    }
}
