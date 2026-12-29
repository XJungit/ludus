"""Single application façade shared by UI and CLI. No UI dependencies."""
from __future__ import annotations
from pathlib import Path
from typing import Callable

from ..domain import CloudWorldInfo, WorldInfo
from ..infrastructure import config_store, process_guard, world_scanner

Progress = Callable[[str], None]


class AppService:
    """All use-cases of the application live here; adapters stay thin."""

    def __init__(self) -> None:
        self._stats_cache: dict[str, tuple[int, float]] = {}

    def get_config(self) -> dict:
        return config_store.load_config()

    def get_state(self) -> dict:
        return config_store.load_state()

    def mask_token(self, cfg: dict | None = None) -> str:
        return config_store.mask_token(cfg or self.get_config())

    def effective_roots(self, cfg: dict | None = None) -> list[Path]:
        cfg = cfg or self.get_config()
        roots = [Path(r) for r in cfg.get("roots", []) if r]
        return roots or world_scanner.default_roots()

    def save_settings(self, repo: str, branch: str, roots: list[str], token: str | None = None) -> dict:
        cfg = self.get_config()
        cfg["repo"] = repo.strip()
        cfg["branch"] = branch.strip() or "main"
        cfg["roots"] = [r.strip() for r in roots if r.strip()]
        config_store.save_config(cfg)
        if token and token.strip():
            config_store.set_token(token.strip(), cfg)
        return self.get_config()

    def set_token(self, token: str) -> dict:
        return config_store.set_token(token, self.get_config())

    def list_worlds(self, cfg: dict | None = None) -> list[WorldInfo]:
        self._stats_cache.clear()
        return world_scanner.discover_worlds(self.effective_roots(cfg))

    def world_stats(self, world: WorldInfo) -> tuple[int, float]:
        """Cached per discovery cycle so UI redraws never re-walk world folders."""
        cached = self._stats_cache.get(world.key)
        if cached is not None:
            return cached
        stats = world_scanner.world_stats(world.source)
        self._stats_cache[world.key] = stats
        return stats

    def sync_state(self, key: str) -> dict:
        info = self.get_state().get("worlds", {}).get(key)
        if not info:
            return {"synced": False, "commit": None, "last_backup_at": None}
        return {"synced": True, "commit": info.get("last_commit"), "last_backup_at": info.get("last_backup_at")}

    def last_sync(self) -> tuple[str | None, str | None]:
        state = self.get_state()
        return state.get("last_backup_at"), state.get("last_remote_commit")

    def game_running(self) -> list[int]:
        return process_guard.is_game_running()

    def set_auto_backup(self, enabled: bool, interval_minutes: int) -> dict:
        try:
            minutes = int(interval_minutes)
        except (TypeError, ValueError):
            raise ValueError("自动备份间隔需为 1–1440 分钟")
        if not 1 <= minutes <= 1440:
            raise ValueError("自动备份间隔需在 1–1440 分钟之间")
        cfg = self.get_config()
        cfg["auto_backup"] = {"enabled": bool(enabled), "interval_minutes": minutes}
        config_store.save_config(cfg)
        return cfg

    def set_close_to_tray(self, enabled: bool) -> dict:
        cfg = self.get_config()
        cfg["close_to_tray"] = bool(enabled)
        config_store.save_config(cfg)
        return cfg

    def auto_backup_candidates(self, worlds: list[WorldInfo], state: dict | None = None) -> list[WorldInfo]:
        """Worlds already in cloud state whose local files changed since the last backup."""
        state = state if state is not None else self.get_state()
        synced = state.get("worlds", {}) or {}
        result: list[WorldInfo] = []
        for w in worlds:
            info = synced.get(w.key)
            if not info:
                continue
            if not info.get("fingerprint") or info.get("fingerprint") != world_scanner.world_fingerprint(w.source):
                result.append(w)
        return result

    def ensure_configured(self) -> dict:
        cfg = self.get_config()
        if not cfg.get("repo"):
            raise ValueError("请先配置 GitHub 私有仓库")
        return cfg

    def backup(self, worlds: list[WorldInfo], *, conflict_copy: bool = False, force: bool = False, progress: Progress | None = None) -> dict:
        from . import sync_service
        return sync_service.backup(self.ensure_configured(), worlds, conflict_copy=conflict_copy, force=force, progress=progress)

    def history(self, world: WorldInfo, limit: int = 30) -> list[dict]:
        from . import sync_service
        return sync_service.history(self.ensure_configured(), world, limit)

    def list_cloud_worlds(self, cfg: dict | None = None, progress: Progress | None = None) -> list[CloudWorldInfo]:
        """Cloud archives exist independently of local folders; missing local saves are still listed."""
        from . import sync_service
        cfg = cfg or self.ensure_configured()
        entries = sync_service.list_cloud_worlds(cfg, progress=progress)
        roots = self.effective_roots(cfg)
        local_keys = {w.key for w in world_scanner.discover_worlds(roots)}
        result: list[CloudWorldInfo] = []
        for item in entries:
            parent = world_scanner.restore_parent(roots, item["key"], item["instance"])
            result.append(CloudWorldInfo(
                key=item["key"],
                name=item["name"],
                instance=item["instance"],
                last_backup_at=item["last_backup_at"],
                last_commit=item["last_commit"],
                repo_path=item["repo_path"],
                local_exists=item["key"] in local_keys,
                target_parent=str(parent),
            ))
        return result

    def restore_cloud_world(self, cloud: CloudWorldInfo, progress: Progress | None = None) -> dict:
        """Restore a cloud archive to a new local folder, even if the local save is gone."""
        from . import sync_service
        cfg = self.ensure_configured()
        roots = self.effective_roots(cfg)
        parent = world_scanner.restore_parent(roots, cloud.key, cloud.instance)
        parent.mkdir(parents=True, exist_ok=True)
        root = world_scanner.root_for_key(roots, cloud.key)
        world = WorldInfo(
            key=cloud.key,
            name=cloud.name,
            instance=cloud.instance,
            source=parent / cloud.name,
            root=root,
        )
        return sync_service.restore(cfg, world, commit=None, replace=False, progress=progress)

    def restore(self, world: WorldInfo, *, commit: str | None = None, replace: bool = False, progress: Progress | None = None) -> dict:
        from . import sync_service
        return sync_service.restore(self.ensure_configured(), world, commit=commit, replace=replace, progress=progress)

    def delete_cloud_world(self, world: WorldInfo, *, progress: Progress | None = None) -> dict:
        from . import sync_service
        return sync_service.delete_cloud_world(self.ensure_configured(), world, progress=progress)

    def test_connection(self, progress: Progress | None = None) -> str | None:
        from . import sync_service
        cfg = self.ensure_configured()
        be = sync_service.make_backend(cfg)
        be.ensure_init()
        head = be.fetch()
        if progress:
            progress("连接成功，远端 HEAD：" + (head[:8] if head else "<空仓库>"))
        return head
