"""Pure domain models and errors. No IO, no UI dependencies."""
from __future__ import annotations
from dataclasses import dataclass
from pathlib import Path

EXCLUDE_FILES = {"session.lock", "thumbs.db", ".ds_store", "desktop.ini"}
EXCLUDE_DIRS = {".git", "__pycache__"}


class GitError(RuntimeError):
    pass


class ConflictError(RuntimeError):
    pass


@dataclass(frozen=True)
class WorldInfo:
    key: str          # repo-relative stable key
    name: str         # world folder name
    instance: str     # "default" | version | instance name
    source: Path      # absolute path to world folder
    root: Path        # absolute path to game root

    @property
    def repo_path(self) -> str:
        return "worlds/" + self.key.replace("\\", "/")


@dataclass(frozen=True)
class CloudWorldInfo:
    key: str
    name: str
    instance: str
    last_backup_at: str
    last_commit: str
    repo_path: str
    local_exists: bool
    target_parent: str


@dataclass(frozen=True)
class Snapshot:
    sha: str
    date: str
    message: str
