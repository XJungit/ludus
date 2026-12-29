use crate::model::Snapshot;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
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
        return Err("GitHub 仓库未配置（格式 owner/repo，或本地 bare 仓库路径）".to_string());
    }
    if repo.starts_with("http://")
        || repo.starts_with("https://")
        || repo.starts_with("file://")
        || Path::new(repo).is_absolute()
    {
        return Ok(repo.to_string());
    }
    Ok(format!("https://github.com/{repo}.git"))
}

#[derive(Clone, Debug)]
pub struct GitBackend {
    pub repo_dir: PathBuf,
    pub remote: String,
    pub token: String,
    pub branch: String,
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
        cmd.env("GIT_CONFIG_NOSYSTEM", "1");
        if !self.token.is_empty() {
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
            return Err(format!("git {} 失败：{}", args.join(" "), stderr));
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
                rows.push(Snapshot {
                    sha: parts[0].to_string(),
                    date: parts[1].to_string(),
                    message: parts[2].to_string(),
                });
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
