"""Thin Git CLI backend with header-based GitHub token authentication."""
from __future__ import annotations

import base64
import io
import os
import subprocess
import tarfile
from pathlib import Path
from typing import Iterable


from ..domain import GitError


def resolve_remote(repo: str) -> str:
    repo = repo.strip()
    if not repo:
        raise GitError("GitHub 仓库未配置（格式 owner/repo，或本地 bare 仓库路径）")
    if repo.startswith(("http://", "https://", "file://")) or Path(repo).is_absolute():
        return repo
    return f"https://github.com/{repo}.git"


class GitBackend:
    def __init__(self, repo_dir: Path, remote: str, token: str = "", branch: str = "main"):
        self.repo_dir = repo_dir
        self.remote = resolve_remote(remote)
        self.token = token.strip()
        self.branch = branch or "main"

    def _env(self) -> dict[str, str]:
        env = os.environ.copy()
        env["GIT_TERMINAL_PROMPT"] = "0"
        env["GIT_CONFIG_NOSYSTEM"] = "1"
        return env

    def _auth(self) -> list[str]:
        if not self.token:
            return []
        cred = base64.b64encode(f"x-access-token:{self.token}".encode("utf-8")).decode("ascii")
        return ["-c", f"http.extraheader=AUTHORIZATION: basic {cred}"]

    def run(self, *args: str, check: bool = True, input_bytes: bytes | None = None) -> subprocess.CompletedProcess:
        cmd = ["git", *self._auth(), *args]
        flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
        proc = subprocess.run(
            cmd, cwd=self.repo_dir, input=input_bytes,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=self._env(),
            creationflags=flags,
        )
        if check and proc.returncode != 0:
            stderr = proc.stderr.decode("utf-8", "replace").strip()
            # Never echo the authorization header in error messages.
            if self.token:
                cred = base64.b64encode(f"x-access-token:{self.token}".encode("utf-8")).decode("ascii")
                stderr = stderr.replace(cred, "<redacted>")
            raise GitError(f"git {' '.join(args)} 失败：{stderr}")
        return proc

    def ensure_init(self) -> None:
        self.repo_dir.mkdir(parents=True, exist_ok=True)
        if not (self.repo_dir / ".git").exists():
            self.run("init", "-b", self.branch)
            self.run("config", "user.name", "Ludus")
            self.run("config", "user.email", "ludus@local")
            self.run("remote", "add", "origin", self.remote)
        else:
            self.run("remote", "set-url", "origin", self.remote)

    @staticmethod
    def _rev(proc: subprocess.CompletedProcess) -> str | None:
        value = proc.stdout.decode("utf-8", "replace").strip()
        return value or None

    def remote_head(self) -> str | None:
        p = self.run("rev-parse", "--verify", f"refs/remotes/origin/{self.branch}", check=False)
        return self._rev(p)

    def local_head(self) -> str | None:
        p = self.run("rev-parse", "--verify", "HEAD", check=False)
        return self._rev(p)

    def fetch(self) -> str | None:
        p = self.run("fetch", "origin", f"+refs/heads/{self.branch}:refs/remotes/origin/{self.branch}", check=False)
        if p.returncode != 0:
            err = p.stderr.decode("utf-8", "replace").lower()
            if "couldn't find remote ref" in err or "not found" in err:
                return None
            raise GitError(f"git fetch 失败：{p.stderr.decode('utf-8', 'replace').strip()}")
        return self.remote_head()

    def unpushed_count(self) -> int:
        if not self.remote_head():
            return 1 if self.local_head() else 0
        out = self.run("rev-list", "--count", f"origin/{self.branch}..HEAD").stdout.decode("utf-8", "replace").strip()
        return int(out or "0")

    def has_changes(self, paths: Iterable[str] = ()) -> bool:
        args = ["status", "--porcelain", "--"]
        args.extend(paths)
        return bool(self.run(*args).stdout.strip())

    def add(self, paths: Iterable[str]) -> None:
        args = ["add", "-A", "--"]
        args.extend(paths)
        self.run(*args)

    def commit(self, message: str) -> str | None:
        p = self.run("diff", "--cached", "--quiet", check=False)
        if p.returncode == 0:
            return None
        self.run("commit", "-m", message)
        return self.local_head()

    def push(self) -> None:
        self.run("push", "origin", f"HEAD:refs/heads/{self.branch}")

    def reset_hard(self, rev: str) -> None:
        self.run("reset", "--hard", rev)

    def log(self, path: str | None = None, limit: int = 30) -> list[dict[str, str]]:
        args = ["log", "--format=%H%x1f%ci%x1f%s", "-n", str(limit)]
        if path:
            args += ["--", path]
        out = self.run(*args).stdout.decode("utf-8", "replace").strip()
        rows = []
        for line in out.splitlines():
            parts = line.split("\x1f")
            if len(parts) == 3:
                rows.append({"sha": parts[0], "date": parts[1], "message": parts[2]})
        return rows

    def remote_tree_paths(self, rev: str) -> list[str]:
        out = self.run("ls-tree", "-r", "-z", "--name-only", rev).stdout
        return [item for item in out.decode("utf-8", "replace").split("\0") if item]

    def show_file(self, rev: str, path: str) -> str | None:
        proc = self.run("show", f"{rev}:{path}", check=False)
        if proc.returncode != 0:
            return None
        return proc.stdout.decode("utf-8", "replace")

    def last_commit_for_path(self, rev: str, path: str) -> str:
        proc = self.run("log", "-1", "--format=%H", rev, "--", path, check=False)
        if proc.returncode != 0:
            return ""
        return proc.stdout.decode("utf-8", "replace").strip()

    def last_commit_date_for_path(self, rev: str, path: str) -> str:
        proc = self.run("log", "-1", "--format=%cI", rev, "--", path, check=False)
        if proc.returncode != 0:
            return ""
        return proc.stdout.decode("utf-8", "replace").strip()

    def export_tree(self, commit: str, path: str, dest: Path) -> None:
        dest.mkdir(parents=True, exist_ok=True)
        data = self.run("archive", commit, path).stdout
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as tar:
            for member in tar.getmembers():
                target = (dest / member.name).resolve()
                if not str(target).startswith(str(dest.resolve())):
                    raise GitError("archive contains unsafe path")
            tar.extractall(dest)
