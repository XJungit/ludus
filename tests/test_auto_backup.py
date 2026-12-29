"""Regression test: scheduled auto backup, change detection, safety skips and tray round-trip."""
import os, shutil, stat, subprocess, sys, tempfile, time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

def rmtree(p):
    if p.exists():
        shutil.rmtree(p, onerror=lambda fn, path, exc: (os.chmod(path, stat.S_IWRITE), fn(path)))

def pump(root, app, timeout=20.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        root.update()
        if not app.busy and not app._pending and app.q.empty() and not app._game_probe_running:
            return True
        time.sleep(0.01)
    return False

def remote_commits(remote):
    p = subprocess.run(["git", "-C", str(remote), "rev-list", "--count", "HEAD"], capture_output=True, text=True, check=True)
    return int(p.stdout.strip() or "0")

def main():
    td = Path(tempfile.mkdtemp(prefix="mccloud_auto_"))
    try:
        home, game, remote = td / "home", td / "game", td / "remote.git"
        for name in ("Alpha", "Beta"):
            wd = game / "saves" / name
            (wd / "region").mkdir(parents=True)
            (wd / "level.dat").write_bytes(("level-" + name).encode())
            (wd / "region" / "r.0.0.mca").write_bytes(b"x" * 128)
        os.environ["LUDUS_HOME"] = str(home)
        subprocess.run(["git", "init", "--bare", "-b", "main", str(remote)], check=True, capture_output=True)

        import tkinter as tk
        from ludus.infrastructure import process_guard
        process_guard.is_game_running = lambda: []  # deterministic on machines with Minecraft open
        from ludus.application.app_service import AppService
        import ludus.ui.app as ui
        errors = []
        ui.messagebox.showerror = lambda title, msg, **kw: errors.append((title, msg))

        svc = AppService()
        svc.save_settings(str(remote), "main", [str(game)])
        worlds = svc.list_worlds()
        svc.backup(worlds, force=True)
        assert all(svc.sync_state(w.key)["synced"] for w in worlds)
        base_commits = remote_commits(remote)

        root = tk.Tk(); root.withdraw()
        app = ui.App(root)
        app.cfg = svc.set_auto_backup(True, 15)
        app.reload_worlds()

        # 1) no file changes -> no commit, timer rescheduled
        app._auto_backup_tick()
        pump(root, app)
        assert remote_commits(remote) == base_commits, "unchanged files must not create a commit"
        assert "没有文件变化" in app.log.get("1.0", "end")
        assert app._auto_job is not None, "auto backup timer must be rescheduled"

        # 2) local change -> exactly one auto backup commit
        (game / "saves" / "Alpha" / "region" / "r.0.0.mca").write_bytes(b"alpha-changed-data")
        app._auto_backup_tick()
        assert pump(root, app), "auto backup task did not finish"
        assert remote_commits(remote) == base_commits + 1
        assert "自动备份" in app.log.get("1.0", "end")
        assert "开始：自动备份" in app.log.get("1.0", "end")
        state_now = svc.get_state()
        assert state_now["worlds"][worlds[0].key].get("fingerprint")
        assert svc.auto_backup_candidates(svc.list_worlds(), state_now) == []
        assert app._auto_job is not None

        # 3) game running -> skip; after game exits -> backup proceeds
        app.svc.game_running = lambda: [4242]
        (game / "saves" / "Beta" / "region" / "r.0.0.mca").write_bytes(b"beta-changed-data")
        before = remote_commits(remote)
        app._auto_backup_tick()
        pump(root, app)
        assert remote_commits(remote) == before, "must skip while game is running"
        assert "Minecraft 运行中" in app.log.get("1.0", "end")
        app.svc.game_running = lambda: []
        app._auto_backup_tick()
        assert pump(root, app)
        assert remote_commits(remote) == before + 1, "backup must resume after game exits"

        # 4) deleted cloud world must not be auto re-uploaded
        alpha = next(w for w in svc.list_worlds() if w.name == "Alpha")
        svc.delete_cloud_world(alpha)
        (game / "saves" / "Alpha" / "region" / "r.0.0.mca").write_bytes(b"alpha-after-cloud-delete")
        before = remote_commits(remote)
        app._auto_backup_tick()
        pump(root, app)
        assert remote_commits(remote) == before, "deleted-cloud world must stay out of auto backup"
        assert not svc.sync_state(alpha.key)["synced"]

        # 5) validation and disabling
        try:
            svc.set_auto_backup(True, 0)
            raise AssertionError("interval 0 must be rejected")
        except ValueError:
            pass
        app.cfg = svc.set_auto_backup(False, 30)
        app._schedule_auto_backup(announce=False)
        assert app._auto_job is None

        # 6) tray hide -> left-click restore round-trip
        app.cfg = svc.set_auto_backup(True, 15)
        app.cfg = svc.set_close_to_tray(True)
        app._hide_to_tray()
        assert app._in_tray and app._tray is not None and app._tray.available, "tray icon must be created"
        app._tray.ping_show()
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline and app._in_tray:
            root.update(); time.sleep(0.02)
        assert not app._in_tray, "tray click should restore the window"
        assert root.state() == "normal"
        app._really_quit()
        assert not errors, errors
        print("AUTO BACKUP + TRAY OK")
    finally:
        rmtree(td)

if __name__ == "__main__":
    main()
