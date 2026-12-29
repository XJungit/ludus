"""Discover Minecraft Java worlds across launchers and version-isolated layouts."""
from __future__ import annotations

import hashlib
import os
import re
from ..domain import WorldInfo, EXCLUDE_FILES, EXCLUDE_DIRS
from pathlib import Path

_INVALID_CHARS = set('<>:"/\\|') | {chr(c) for c in range(32)}


def sanitize(name: str) -> str:
    cleaned = "".join("_" if ch in _INVALID_CHARS else ch for ch in name).strip(" .")
    return cleaned or "unnamed"


def default_roots() -> list[Path]:
    candidates = [
        Path(os.environ.get("APPDATA", "")) / ".minecraft",
        Path(os.environ.get("USERPROFILE", "")) / ".minecraft",
        Path.cwd() / ".minecraft",
        Path.cwd(),
    ]
    result: list[Path] = []
    for p in candidates:
        if p.is_dir() and p.resolve() not in [r.resolve() for r in result]:
            result.append(p.resolve())
    return result


def root_slug(root: Path | str) -> str:
    resolved = Path(root).expanduser().resolve()
    return sanitize(resolved.name) + "_" + hashlib.sha1(str(resolved).lower().encode("utf-8")).hexdigest()[:6]


def root_for_key(roots: list[Path | str], key: str) -> Path:
    prefix = key.split("/", 1)[0]
    resolved_roots = [Path(r).expanduser().resolve() for r in roots]
    for root in resolved_roots:
        if root_slug(root) == prefix:
            return root
    return resolved_roots[0] if resolved_roots else Path.cwd()


def restore_parent(roots: list[Path | str], key: str, instance: str) -> Path:
    """Choose the save folder for restoring a cloud-only archive to its original game root."""
    root = root_for_key(roots, key)
    if instance and instance != "default":
        candidates = (
            root / "versions" / instance / "saves",
            root / "instances" / instance / ".minecraft" / "saves",
            root / "instances" / instance / "saves",
        )
        for candidate in candidates:
            if candidate.parent.is_dir():
                return candidate
    return root / "saves"


def _candidate_world_dirs(root: Path) -> list[tuple[str, Path]]:
    """Return (instance_label, saves_dir) pairs for common launcher layouts."""
    patterns = [
        ("default", root / "saves"),
        ("default", root / "minecraftWorlds"),
    ]
    versions = root / "versions"
    if versions.is_dir():
        for version in sorted(versions.iterdir()):
            if version.is_dir():
                patterns.append((sanitize(version.name), version / "saves"))
    instances = root / "instances"
    if instances.is_dir():
        for inst in sorted(instances.iterdir()):
            if inst.is_dir():
                patterns.append((sanitize(inst.name), inst / ".minecraft" / "saves"))
                patterns.append((sanitize(inst.name), inst / "saves"))
    return patterns


def discover_worlds(roots: list[Path | str]) -> list[WorldInfo]:
    found: list[WorldInfo] = []
    seen: set[Path] = set()
    for raw in roots:
        root = Path(raw).expanduser().resolve()
        if not root.is_dir():
            continue
        slug = root_slug(root)
        for instance, saves_dir in _candidate_world_dirs(root):
            if not saves_dir.is_dir():
                continue
            for world_dir in sorted(saves_dir.iterdir()):
                if not world_dir.is_dir():
                    continue
                resolved = world_dir.resolve()
                if resolved in seen:
                    continue
                if not (world_dir / "level.dat").is_file():
                    continue
                seen.add(resolved)
                key = f"{slug}/{instance}/{sanitize(world_dir.name)}"
                found.append(WorldInfo(key=key, name=world_dir.name, instance=instance, source=resolved, root=root))
    found.sort(key=lambda w: w.key)
    return found


def iter_world_files(world_dir: Path) -> list[Path]:
    """List relative-safe files of a world, excluding transient lock files."""
    result: list[Path] = []
    for dirpath, dirnames, filenames in os.walk(world_dir):
        dirnames[:] = [d for d in dirnames if d.lower() not in EXCLUDE_DIRS]
        for fn in filenames:
            if fn.lower() in EXCLUDE_FILES:
                continue
            result.append(Path(dirpath) / fn)
    return sorted(result)


def world_stats(world_dir: Path) -> tuple[int, float]:
    """Count files and total MB with os.scandir (no Path objects, no sorting)."""
    count = 0
    total = 0
    stack = [str(world_dir)]
    while stack:
        folder = stack.pop()
        try:
            with os.scandir(folder) as entries:
                for entry in entries:
                    name = entry.name.lower()
                    try:
                        if entry.is_dir(follow_symlinks=False):
                            if name not in EXCLUDE_DIRS:
                                stack.append(entry.path)
                        elif entry.is_file(follow_symlinks=False) and name not in EXCLUDE_FILES:
                            count += 1
                            total += entry.stat(follow_symlinks=False).st_size
                    except OSError:
                        continue
        except OSError:
            continue
    return count, total / (1024 * 1024)


def world_fingerprint(world_dir: Path) -> str:
    """Cheap change detector: file count, total bytes, newest mtime and mtime sum."""
    count = 0
    total = 0
    newest = 0
    mtime_sum = 0
    stack = [str(world_dir)]
    while stack:
        folder = stack.pop()
        try:
            with os.scandir(folder) as entries:
                for entry in entries:
                    name = entry.name.lower()
                    try:
                        if entry.is_dir(follow_symlinks=False):
                            if name not in EXCLUDE_DIRS:
                                stack.append(entry.path)
                        elif entry.is_file(follow_symlinks=False) and name not in EXCLUDE_FILES:
                            st = entry.stat(follow_symlinks=False)
                            count += 1
                            total += st.st_size
                            mt = st.st_mtime_ns
                            mtime_sum += mt
                            if mt > newest:
                                newest = mt
                    except OSError:
                        continue
        except OSError:
            continue
    return f"{count}:{total}:{newest}:{mtime_sum}"
