"""Regression test: cloud archive remains visible and restorable after local save is destroyed."""
import os, shutil, stat, subprocess, sys, tempfile, time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

def rmtree(p):
    if p.exists():
        shutil.rmtree(p, onerror=lambda fn, path, exc: (os.chmod(path, stat.S_IWRITE), fn(path)))

def pump(root, app, timeout=25.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        root.update()
        if not app.busy and not app._pending and app.q.empty() and not app._game_probe_running and not app._cloud_loading:
            return True
        time.sleep(0.01)
    return False

def main():
    td = Path(tempfile.mkdtemp(prefix="ludus_cloud_restore_"))
    try:
        home, game, remote = td / "home", td / "game", td / "remote.git"
        world_dir = game / "saves" / "NEW"
        (world_dir / "region").mkdir(parents=True)
        (world_dir / "level.dat").write_bytes(b"level-data-important" * 16)
        (world_dir / "region" / "r.0.0.mca").write_bytes(bytes(range(256)) * 8)
        (world_dir / "icon.png").write_bytes(b"not-a-real-png-but-unique-file")
        os.environ["LUDUS_HOME"] = str(home)
        subprocess.run(["git", "init", "--bare", "-b", "main", str(remote)], check=True, capture_output=True)

        import tkinter as tk
        from ludus.infrastructure import process_guard
        process_guard.is_game_running = lambda: []
        from ludus.application.app_service import AppService
        import ludus.ui.app as ui
        infos, errors = [], []
        ui.messagebox.askyesno = lambda *a, **k: True
        ui.messagebox.showinfo = lambda *a, **k: infos.append(a)
        ui.messagebox.showerror = lambda *a, **k: errors.append(a)
        ui.messagebox.showwarning = lambda *a, **k: errors.append(a)

        svc = AppService()
        svc.save_settings(str(remote), "main", [str(game)])
        worlds = svc.list_worlds()
        assert len(worlds) == 1 and worlds[0].name == "NEW"
        svc.backup(worlds, force=True)
        key = worlds[0].key
        assert svc.sync_state(key)["synced"]

        # Simulate total loss of the local save folder (no recycle bin here).
        rmtree(world_dir)
        assert not world_dir.exists()
        assert svc.list_worlds() == []

        # Service: cloud list is independent of local files.
        cloud = svc.list_cloud_worlds()
        assert len(cloud) == 1, cloud
        cw = cloud[0]
        assert cw.key == key and cw.name == "NEW" and not cw.local_exists
        assert cw.last_backup_at, "cloud list must expose backup time"
        assert Path(cw.target_parent) == game / "saves", cw.target_parent

        # UI: cloud view lists the missing local save and restores it in place.
        root = tk.Tk(); root.withdraw()
        app = ui.App(root)
        assert app.worlds == [], app.worlds
        app._nav("cloud")
        assert pump(root, app), "cloud list did not finish loading"
        assert app.cloud_loaded and len(app.cloud_worlds) == 1
        assert app.selected_cloud is not None and app.selected_cloud.key == key
        rows = app.cloud_table.get_children()
        assert len(rows) == 1 and app.cloud_table.item(rows[0], "values")[3] == "本地缺失", app.cloud_table.item(rows[0], "values")
        assert "本地缺失" in app.cloud_detail_status.cget("text")
        assert str(app.cloud_restore_btn.cget("state")) == "normal"
        app.restore_selected_cloud()
        assert pump(root, app), "cloud restore task did not finish"
        assert not errors, errors
        assert world_dir.is_dir(), "missing local save was not restored in place"
        assert (world_dir / "level.dat").read_bytes() == b"level-data-important" * 16
        assert (world_dir / "region" / "r.0.0.mca").read_bytes() == bytes(range(256)) * 8
        assert (world_dir / "icon.png").read_bytes() == b"not-a-real-png-but-unique-file"
        assert [w.name for w in app.worlds] == ["NEW"], [w.name for w in app.worlds]
        assert any(w.key == key for w in app.worlds)
        assert infos and "恢复完成" in infos[-1][0], infos
        root.update()
        rows = app.cloud_table.get_children()
        assert len(rows) == 1 and app.cloud_table.item(rows[0], "values")[3] == "本地存在", app.cloud_table.item(rows[0], "values")

        # Service: delete local save again and restore directly via service.
        app._really_quit()
        rmtree(world_dir)
        cloud = svc.list_cloud_worlds()
        assert len(cloud) == 1 and not cloud[0].local_exists
        result = svc.restore_cloud_world(cloud[0])
        assert result["path"] == str(world_dir), result
        assert (world_dir / "level.dat").is_file()
        assert [w.name for w in svc.list_worlds()] == ["NEW"]

        # Backing up one archive must not wipe metadata of other cloud archives.
        import json
        other = game / "saves" / "OTHER"
        other.mkdir()
        (other / "level.dat").write_bytes(b"other-level")
        two = svc.list_worlds()
        assert len(two) == 2
        svc.backup(two, force=True)
        svc.backup([w for w in two if w.name == "NEW"], force=True)
        manifest = json.loads((td / "home" / "repo" / "manifest.json").read_text(encoding="utf-8"))
        assert any(k.endswith("/OTHER") for k in manifest["worlds"]), manifest["worlds"].keys()
        print("CLOUD-ONLY RESTORE OK")
    finally:
        rmtree(td)

if __name__ == "__main__":
    main()
