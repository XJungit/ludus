"""Backup, history and restore logic built on Git snapshots."""
from __future__ import annotations

import json
import shutil
import tempfile
from datetime import datetime
from pathlib import Path
from typing import Callable

from ..domain import ConflictError, EXCLUDE_DIRS, EXCLUDE_FILES, GitError, WorldInfo
from ..infrastructure import config_store, process_guard, world_scanner
from ..infrastructure.git_gateway import GitBackend


Progress = Callable[[str], None]


def _now() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")


def _stamp() -> str:
    return datetime.now().strftime("%Y%m%d_%H%M%S")


def make_backend(cfg: dict) -> GitBackend:
    return GitBackend(config_store.repo_path(), cfg["repo"], config_store.get_token(cfg), cfg.get("branch", "main"))


def _copy_world(world: WorldInfo, dest: Path) -> tuple[int, int]:
    if dest.exists():
        shutil.rmtree(dest)
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(
        world.source, dest,
        ignore=shutil.ignore_patterns(*EXCLUDE_FILES, *EXCLUDE_DIRS),
        dirs_exist_ok=True,
    )
    files = world_scanner.iter_world_files(dest)
    return len(files), sum(p.stat().st_size for p in files)


def _is_ancestor(git: GitBackend, ancestor: str, descendant: str) -> bool:
    return git.run("merge-base", "--is-ancestor", ancestor, descendant, check=False).returncode == 0


def _check_remote_conflict(git: GitBackend, state: dict) -> bool:
    """True when remote advanced independently since our last sync."""
    remote = git.remote_head()
    local = git.local_head()
    last = state.get("last_remote_commit")
    if not remote:
        return False
    if last and remote != last:
        # If our local HEAD already descends from remote, it is only an unpushed
        # commit of ours, not a foreign update.
        if local and _is_ancestor(git, remote, local):
            return False
        return True
    if git.unpushed_count() > 0 and local and remote != local:
        return not _is_ancestor(git, remote, local)
    return False


def _write_manifest(cfg: dict, worlds: list[WorldInfo], stats: dict[str, dict], ts: str) -> None:
    path = config_store.repo_path() / "manifest.json"
    existing_worlds: dict = {}
    if path.is_file():
        try:
            old = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(old, dict) and isinstance(old.get("worlds"), dict):
                existing_worlds = old["worlds"]
        except (ValueError, OSError, TypeError):
            existing_worlds = {}
    data = {
        "generated_at": ts,
        "device_id": cfg.get("device_id", ""),
        # Keep metadata for archives that were not part of this backup run.
        "worlds": dict(existing_worlds),
    }
    for w in worlds:
        data["worlds"][w.key] = {
            "name": w.name,
            "instance": w.instance,
            "last_backup_at": ts,
            **stats.get(w.key, {}),
        }
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")


def backup(
    cfg: dict,
    worlds: list[WorldInfo],
    *,
    conflict_copy: bool = False,
    force: bool = False,
    progress: Progress | None = None,
) -> dict:
    def log(msg: str) -> None:
        if progress:
            progress(msg)

    if not worlds:
        raise ValueError("没有选中的世界")
    pids = process_guard.is_game_running()
    if pids and not force:
        raise RuntimeError(f"检测到 Minecraft 仍在运行（javaw.exe PID: {pids}），请先退出游戏再备份；如确需强制，可传 force=True")

    git = make_backend(cfg)
    git.ensure_init()
    log("拉取远端...")
    git.fetch()
    state = config_store.load_state()
    if git.local_head() is None and git.remote_head():
        git.reset_hard(git.remote_head())

    if _check_remote_conflict(git, state):
        if not conflict_copy:
            raise ConflictError(
                "远端仓库已被其他设备更新，为避免覆盖，已中止本次备份。"
                "请先执行 history/restore 同步远端，或设置 conflict_copy=True 保留本地冲突副本。"
            )
        log("检测到冲突，保存为本地冲突副本...")
        if git.remote_head():
            git.reset_hard(git.remote_head())
        ts_conflict = _stamp()
        paths = []
        for w in worlds:
            dest = config_store.repo_path() / "conflicts" / f"{w.key}__{ts_conflict}"
            _copy_world(w, dest)
            paths.append(dest.relative_to(config_store.repo_path()).as_posix())
        git.add(paths)
        sha = git.commit(f"[conflict] {cfg.get('device_id', '')} {ts_conflict}")
        if sha:
            git.push()
            state["last_remote_commit"] = sha
            state["last_backup_at"] = ts_conflict
            config_store.save_state(state)
            return {"changed": True, "conflict_copy": True, "commit": sha, "worlds": [w.key for w in worlds]}
        return {"changed": False, "conflict_copy": True}

    ts = _now()
    stats: dict[str, dict] = {}
    fingerprints: dict[str, str] = {}
    for w in worlds:
        log(f"复制 {w.name} ({w.instance}) ...")
        dest = config_store.repo_path() / w.repo_path
        count, size = _copy_world(w, dest)
        stats[w.key] = {"file_count": count, "total_bytes": size}
        fingerprints[w.key] = world_scanner.world_fingerprint(w.source)

    _write_manifest(cfg, worlds, stats, ts)
    git.add([*(w.repo_path for w in worlds), "manifest.json"])
    sha = git.commit(f"[backup] {cfg.get('device_id', '')} {ts} ({len(worlds)} worlds)")
    if not sha:
        log("没有文件变化，无需提交")
        changed_state = False
        for w in worlds:
            info = state.setdefault("worlds", {}).get(w.key)
            if info is not None and info.get("fingerprint") != fingerprints.get(w.key):
                info["fingerprint"] = fingerprints.get(w.key, "")
                changed_state = True
        if changed_state:
            config_store.save_state(state)
        return {"changed": False, "commit": git.local_head()}

    log("推送到远端...")
    try:
        git.push()
    except GitError as exc:
        # A rejected push means the remote moved during our backup.
        raise ConflictError(f"推送被拒绝（远端可能已更新）：{exc}") from exc

    state["last_remote_commit"] = sha
    state["last_backup_at"] = ts
    state.setdefault("worlds", {})
    for w in worlds:
        state["worlds"][w.key] = {"last_commit": sha, "last_backup_at": ts, **stats[w.key], "fingerprint": fingerprints.get(w.key, "")}
    config_store.save_state(state)
    log(f"备份完成：{sha[:8]}")
    return {"changed": True, "commit": sha, "worlds": [w.key for w in worlds], "stats": stats}


def history(cfg: dict, world: WorldInfo, limit: int = 20) -> list[dict[str, str]]:
    git = make_backend(cfg)
    git.ensure_init()
    git.fetch()
    return git.log(world.repo_path, limit)


def list_cloud_worlds(cfg: dict, *, progress: Progress | None = None) -> list[dict[str, str]]:
    """List every archive present in the remote HEAD, independently of local files."""
    def log(msg: str) -> None:
        if progress:
            progress(msg)

    git = make_backend(cfg)
    git.ensure_init()
    log("拉取远端...")
    git.fetch()
    remote = git.remote_head()
    if not remote:
        return []
    paths = git.remote_tree_paths(remote)
    keys: set[str] = set()
    for path in paths:
        parts = path.split("/")
        if len(parts) >= 5 and parts[0] == "worlds":
            keys.add("/".join(parts[1:4]))
    manifest: dict = {}
    raw = git.show_file(remote, "manifest.json")
    if raw:
        try:
            data = json.loads(raw)
            if isinstance(data, dict) and isinstance(data.get("worlds"), dict):
                manifest = data["worlds"]
        except (ValueError, TypeError):
            manifest = {}
    result: list[dict[str, str]] = []
    for key in sorted(keys):
        parts = key.split("/")
        if len(parts) < 3:
            continue
        meta = manifest.get(key) if isinstance(manifest.get(key), dict) else {}
        repo_path = "worlds/" + key
        last_commit = git.last_commit_for_path(remote, repo_path)
        last_backup_at = str(meta.get("last_backup_at") or "")
        if not last_backup_at:
            # Older backups rewrote manifest.json with only the worlds backed up
            # in that run; fall back to the last commit touching the archive.
            last_backup_at = git.last_commit_date_for_path(remote, repo_path)
        result.append({
            "key": key,
            "name": str(meta.get("name") or parts[2]),
            "instance": str(meta.get("instance") or parts[1]),
            "last_backup_at": last_backup_at,
            "last_commit": last_commit,
            "repo_path": repo_path,
        })
    return result


def restore(
    cfg: dict,
    world: WorldInfo,
    *,
    commit: str | None = None,
    replace: bool = False,
    progress: Progress | None = None,
) -> dict[str, str]:
    def log(msg: str) -> None:
        if progress:
            progress(msg)

    if process_guard.is_game_running() and not replace:
        pass  # Restoring to a separate folder is safe even while playing.
    elif process_guard.is_game_running() and replace:
        raise RuntimeError("Minecraft 仍在运行，不能替换现有世界，请先退出游戏")

    git = make_backend(cfg)
    git.ensure_init()
    log("拉取远端...")
    git.fetch()
    rev = commit or git.remote_head()
    if not rev:
        raise GitError("远端没有可用快照")

    staging = config_store.get_home() / "staging"
    staging.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="restore_", dir=staging))
    try:
        log(f"导出 {rev[:8]} ...")
        git.export_tree(rev, world.repo_path, tmp)
        staged = tmp / world.repo_path
        if not (staged / "level.dat").is_file():
            raise GitError(f"快照 {rev[:8]} 中找不到 {world.name}/level.dat")
        stamp = _stamp()
        parent = world.source.parent
        if replace:
            backup = parent / f"{world.name}_backup_{stamp}"
            shutil.move(str(world.source), str(backup))
            shutil.move(str(staged), str(world.source))
            return {"action": "replace", "path": str(world.source), "backup": str(backup), "commit": rev}
        target = world.source
        if target.exists():
            target = parent / f"{world.name}_restored_{stamp}"
        shutil.move(str(staged), str(target))
        return {"action": "copy", "path": str(target), "commit": rev}
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def delete_cloud_world(
    cfg: dict,
    world: WorldInfo,
    *,
    progress: Progress | None = None,
) -> dict:
    """Delete a world's cloud copy only; local files are never touched."""
    def log(msg: str) -> None:
        if progress:
            progress(msg)

    git = make_backend(cfg)
    git.ensure_init()
    log("拉取远端...")
    git.fetch()
    state = config_store.load_state()
    if git.local_head() is None and git.remote_head():
        git.reset_hard(git.remote_head())
    if _check_remote_conflict(git, state):
        raise ConflictError("远端已被其他设备更新，请先同步后再删除云端存档")

    dest = config_store.repo_path() / world.repo_path
    if dest.exists():
        shutil.rmtree(dest)
    manifest = config_store.repo_path() / "manifest.json"
    if manifest.is_file():
        data = json.loads(manifest.read_text(encoding="utf-8"))
        data.get("worlds", {}).pop(world.key, None)
        data["generated_at"] = _now()
        manifest.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")

    git.add([world.repo_path, "manifest.json"])
    sha = git.commit(f"[delete-cloud] {cfg.get('device_id', '')} {_now()} {world.key}")
    if not sha:
        log("云端已无该世界存档，无需删除")
        return {"changed": False, "commit": git.local_head(), "world": world.key}

    log("推送删除提交...")
    try:
        git.push()
    except GitError as exc:
        raise ConflictError(f"推送被拒绝（远端可能已更新）：{exc}") from exc

    state["last_remote_commit"] = sha
    state["last_backup_at"] = _now()
    state.setdefault("worlds", {}).pop(world.key, None)
    config_store.save_state(state)
    log(f"云端存档已删除：{sha[:8]}（本地存档未受影响）")
    return {"changed": True, "commit": sha, "world": world.key}
