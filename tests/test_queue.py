"""Regression test: two rapid cloud-delete requests must both run (serial queue)."""
import os, shutil, stat, subprocess, sys, tempfile, time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

def rmtree(p):
    if p.exists():
        shutil.rmtree(p, onerror=lambda fn, path, exc: (os.chmod(path, stat.S_IWRITE), fn(path)))

def main():
    td = Path(tempfile.mkdtemp(prefix="mccloud_queue_"))
    try:
        home, game, remote = td / "home", td / "game", td / "remote.git"
        for name in ("Alpha", "Beta"):
            wd = game / "saves" / name
            wd.mkdir(parents=True)
            (wd / "level.dat").write_bytes(("level-" + name).encode())
            (wd / "region.mca").write_bytes(b"x" * 128)
        os.environ["LUDUS_HOME"] = str(home)
        subprocess.run(["git", "init", "--bare", "-b", "main", str(remote)], check=True, capture_output=True)

        from ludus.application.app_service import AppService
        svc = AppService()
        svc.save_settings(str(remote), "main", [str(game)])
        worlds = svc.list_worlds()
        assert [w.name for w in worlds] == ["Alpha", "Beta"], [w.name for w in worlds]
        svc.backup(worlds, force=True)
        assert all(svc.sync_state(w.key)["synced"] for w in worlds)

        import tkinter as tk
        import ludus.ui.app as ui
        root = tk.Tk(); root.withdraw()
        errors = []
        ui.messagebox.showerror = lambda title, msg, **kw: errors.append((title, msg))
        app = ui.App(root)
        assert len(app.worlds) == 2

        def enqueue(world):
            def task(log):
                svc.delete_cloud_world(world, progress=log)
            app._run_async(task, on_success=app.reload_worlds, label="删除云端：" + world.name)

        enqueue(worlds[0])
        assert app.busy, "first task should start immediately"
        enqueue(worlds[1])
        assert app.busy and len(app._pending) == 1, "second request must be queued, not dropped"

        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            root.update()
            if not app.busy and not app._pending and app.q.empty() and not app._game_probe_running:
                break
            time.sleep(0.01)
        root.update()
        log_text = app.log.get("1.0", "end")
        app._really_quit()

        assert not errors, errors
        assert "已加入队列" in log_text, log_text
        assert log_text.count("开始：删除云端") == 2, log_text
        for w in worlds:
            assert not svc.sync_state(w.key)["synced"], w.name + " should be deleted from cloud state"
            assert (w.source / "level.dat").is_file(), w.name + " local world must stay intact"
        tree = subprocess.run(["git", "-C", str(remote), "ls-tree", "-r", "--name-only", "HEAD"], capture_output=True, text=True, check=True).stdout
        assert "Alpha/" not in tree and "Beta/" not in tree, tree
        print("QUEUE CONCURRENCY OK")
    finally:
        rmtree(td)

if __name__ == "__main__":
    main()
