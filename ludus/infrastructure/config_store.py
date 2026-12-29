"""Config/state persistence and token accessor."""
from __future__ import annotations
import json
import os
import uuid
from pathlib import Path
from typing import Any
from . import dpapi

APP_NAME = "Ludus"
LEGACY_APP_NAME = "MCCloudSave"
DEFAULT_AUTO_INTERVAL = 15


def get_home() -> Path:
    """Data directory. LUDUS_HOME wins; legacy env var and data dir are migrated automatically."""
    override = os.environ.get("LUDUS_HOME") or os.environ.get("MC_CLOUD_SAVE_HOME")
    if override:
        base = Path(override)
    else:
        local = Path(os.environ["LOCALAPPDATA"])
        base = local / APP_NAME
        legacy = local / LEGACY_APP_NAME
        if not base.exists() and legacy.exists():
            try:
                legacy.rename(base)
            except OSError:
                base = legacy
    base.mkdir(parents=True, exist_ok=True)
    return base


def config_path() -> Path: return get_home() / "config.json"
def state_path() -> Path: return get_home() / "state.json"
def repo_path() -> Path: return get_home() / "repo"


def _load_json(path: Path, default: dict[str, Any]) -> dict[str, Any]:
    if not path.exists(): return dict(default)
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else dict(default)
    except (OSError, json.JSONDecodeError):
        return dict(default)


def _save_json(path: Path, data: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")
    tmp.replace(path)


def _normalize_auto(raw: Any) -> dict[str, Any]:
    raw = raw if isinstance(raw, dict) else {}
    try:
        minutes = int(raw.get("interval_minutes", DEFAULT_AUTO_INTERVAL))
    except (TypeError, ValueError):
        minutes = DEFAULT_AUTO_INTERVAL
    return {"enabled": bool(raw.get("enabled", False)), "interval_minutes": max(1, min(1440, minutes))}


def load_config() -> dict[str, Any]:
    cfg = _load_json(config_path(), {
        "repo": "", "branch": "main", "roots": [],
        "device_id": uuid.uuid4().hex[:8], "token_enc": "",
        "auto_backup": {"enabled": False, "interval_minutes": DEFAULT_AUTO_INTERVAL},
        "close_to_tray": True,
    })
    cfg["auto_backup"] = _normalize_auto(cfg.get("auto_backup"))
    cfg["close_to_tray"] = bool(cfg.get("close_to_tray", True))
    return cfg


def save_config(cfg: dict[str, Any]) -> None: _save_json(config_path(), cfg)
def load_state() -> dict[str, Any]:
    return _load_json(state_path(), {"last_remote_commit": None, "last_backup_at": None, "worlds": {}})
def save_state(state: dict[str, Any]) -> None: _save_json(state_path(), state)


def _env_token() -> str:
    return os.environ.get("LUDUS_TOKEN", "").strip() or os.environ.get("MC_CLOUD_SAVE_TOKEN", "").strip()


def get_token(cfg: dict[str, Any] | None = None) -> str:
    env_token = _env_token()
    if env_token: return env_token
    cfg = cfg or load_config()
    enc = cfg.get("token_enc", "")
    return dpapi.decrypt_token(enc) if enc else ""


def set_token(token: str, cfg: dict[str, Any] | None = None) -> dict[str, Any]:
    cfg = cfg or load_config()
    cfg["token_enc"] = dpapi.encrypt_token(token.strip())
    save_config(cfg)
    return cfg


def mask_token(cfg: dict[str, Any]) -> str:
    if _env_token(): return "<from environment>"
    return "<configured>" if cfg.get("token_enc") else "<none>"
