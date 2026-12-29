"""Thin CLI adapter over AppService."""
from __future__ import annotations
import argparse
import getpass
import os
import sys
from pathlib import Path

from .application.app_service import AppService
from .domain import WorldInfo
from .infrastructure import config_store

SVC = AppService()


def _out(text: str) -> None: print(text, flush=True)
def _progress(msg: str) -> None: _out("  " + msg)


def _find_world(ident: str) -> WorldInfo:
    worlds = SVC.list_worlds()
    if ident.isdigit():
        idx = int(ident) - 1
        if 0 <= idx < len(worlds): return worlds[idx]
        raise ValueError(f"序号 {ident} 超出范围（共 {len(worlds)} 个世界）")
    matches = [w for w in worlds if ident in w.key or ident == w.name or ident in w.source.name]
    if len(matches) == 1: return matches[0]
    if not matches: raise ValueError(f"找不到世界：{ident}（先运行 list 查看）")
    raise ValueError(f"匹配到多个世界，请更精确指定：{[w.key for w in matches]}")


def _cmd_init(args):
    cfg = SVC.get_config()
    roots = list(cfg.get("roots", []))
    for r in args.root or []:
        p = str(Path(r).expanduser().resolve())
        if p not in roots: roots.append(p)
    if not roots: roots = [str(p) for p in SVC.effective_roots()]
    token = args.token or os.environ.get("LUDUS_TOKEN", "") or os.environ.get("MC_CLOUD_SAVE_TOKEN", "")
    if not token and not args.no_token:
        token = getpass.getpass("GitHub PAT（仅授予该私有仓库 Contents 读写，输入不会显示）：")
    SVC.save_settings(args.repo, args.branch, roots, token or None)
    cfg = SVC.get_config()
    _out(f"已初始化。远端：{cfg['repo']}；分支：{cfg['branch']}")
    _out(f"根目录：{cfg['roots']}")
    _out(f"Token：{SVC.mask_token(cfg)}")


def _cmd_roots(args):
    cfg = SVC.get_config()
    roots = list(cfg.get("roots", []))
    for r in args.add or []:
        p = str(Path(r).expanduser().resolve())
        if p not in roots: roots.append(p)
    for r in args.remove or []:
        roots = [x for x in roots if x != r]
    SVC.save_settings(cfg.get("repo", ""), cfg.get("branch", "main"), roots)
    _out("已配置根目录：" + (", ".join(roots) or "<自动发现>"))
    for r in SVC.effective_roots():
        _out(f"  {r}" + ("  [存在]" if Path(r).is_dir() else "  [不存在]"))


def _cmd_list(args):
    worlds = SVC.list_worlds()
    if not worlds:
        _out("未发现任何游戏存档（目前支持 Minecraft 世界，需包含 level.dat）。可用 roots --add 添加游戏根目录。")
        return
    _out(f"共发现 {len(worlds)} 个世界：")
    for i, w in enumerate(worlds, 1):
        count, size = SVC.world_stats(w)
        _out(f"{i:>2}. [{w.key}]  {w.name}  |  {w.instance}  |  {count} 文件 / {size:.1f} MB")
        _out(f"     {w.source}")


def _cmd_backup(args):
    SVC.ensure_configured()
    all_worlds = SVC.list_worlds()
    if args.all: selected = all_worlds
    elif args.world: selected = [_find_world(i) for i in args.world]
    else: raise ValueError("请指定 --world 序号/名称，或使用 --all")
    result = SVC.backup(selected, conflict_copy=args.conflict_copy, force=args.force, progress=_progress)
    _out(f"结果：{result}")


def _cmd_history(args):
    w = _find_world(args.world)
    rows = SVC.history(w, limit=args.limit)
    if not rows: _out("该世界暂无备份历史"); return
    _out(f"{w.name} 的快照（最新在前）：")
    for r in rows: _out(f"  {r['sha'][:8]}  {r['date']}  {r['message']}")


def _cmd_restore(args):
    w = _find_world(args.world)
    result = SVC.restore(w, commit=args.commit, replace=args.replace, progress=_progress)
    if result["action"] == "replace":
        _out(f"已替换现有世界：{result['path']}")
        _out(f"原世界已备份到：{result['backup']}")
    else:
        _out(f"已恢复到新目录（未覆盖原世界）：{result['path']}")
    _out(f"快照：{result['commit'][:8]}")


def _cmd_config(args):
    cfg = SVC.get_config()
    last_at, last_sha = SVC.last_sync()
    _out(f"远端仓库  : {cfg.get('repo') or '<未配置>'}")
    _out(f"分支      : {cfg.get('branch')}")
    _out(f"Token     : {SVC.mask_token(cfg)}")
    _out(f"根目录    : {cfg.get('roots')}")
    _out(f"设备 ID   : {cfg.get('device_id')}")
    _out(f"上次同步  : {last_at}  commit={str(last_sha)[:8]}")
    _out(f"本地工作库: {config_store.repo_path()}")


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="ludus", description="Ludus 游戏存档备份工具（GitHub 私有仓库后端，目前支持 Minecraft 世界）")
    sub = p.add_subparsers(dest="cmd", required=True)
    pi = sub.add_parser("init", help="初始化 GitHub 仓库与 Token")
    pi.add_argument("--repo", required=True); pi.add_argument("--root", action="append")
    pi.add_argument("--branch", default="main"); pi.add_argument("--token")
    pi.add_argument("--no-token", action="store_true"); pi.set_defaults(func=_cmd_init)
    pr = sub.add_parser("roots", help="管理游戏根目录")
    pr.add_argument("--add", action="append"); pr.add_argument("--remove", action="append")
    pr.set_defaults(func=_cmd_roots)
    pl = sub.add_parser("list", help="列出发现的世界"); pl.set_defaults(func=_cmd_list)
    pb = sub.add_parser("backup", help="增量备份世界到 GitHub")
    pb.add_argument("--world", action="append"); pb.add_argument("--all", action="store_true")
    pb.add_argument("--conflict-copy", action="store_true"); pb.add_argument("--force", action="store_true")
    pb.set_defaults(func=_cmd_backup)
    ph = sub.add_parser("history", help="查看世界的备份快照")
    ph.add_argument("--world", required=True); ph.add_argument("--limit", type=int, default=20)
    ph.set_defaults(func=_cmd_history)
    ps = sub.add_parser("restore", help="从快照恢复世界")
    ps.add_argument("--world", required=True); ps.add_argument("--commit")
    ps.add_argument("--replace", action="store_true"); ps.set_defaults(func=_cmd_restore)
    pc = sub.add_parser("config", help="显示当前配置"); pc.set_defaults(func=_cmd_config)
    return p


def main(argv: list[str] | None = None) -> int:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
        sys.stderr.reconfigure(encoding="utf-8")
    args = build_parser().parse_args(argv)
    try:
        args.func(args)
    except (ValueError, RuntimeError, OSError) as exc:
        _out(f"错误：{exc}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
