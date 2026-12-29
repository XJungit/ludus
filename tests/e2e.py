"""End-to-end verification against a local bare Git repository."""
import os, shutil, stat, subprocess, sys, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

def rmtree(p):
    if p.exists():
        shutil.rmtree(p, onerror=lambda fn, path, exc: (os.chmod(path, stat.S_IWRITE), fn(path)))

def run(*cmd, env=None, check=True):
    e = os.environ.copy()
    e["PYTHONIOENCODING"] = "utf-8"
    if env: e.update(env)
    p = subprocess.run(cmd, cwd=ROOT, env=e, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if check and p.returncode != 0:
        raise AssertionError(f"{cmd} failed: {p.stdout}\n{p.stderr}")
    return p

def main():
    with tempfile.TemporaryDirectory(prefix="mccloud_e2e_") as td:
        T = Path(td)
        home, remote, game, other = T / "home", T / "remote.git", T / "game", T / "other"
        home.mkdir(); (game / "saves").mkdir(parents=True)
        os.environ["LUDUS_HOME"] = str(home)
        env = {"LUDUS_HOME": str(home)}
        py = [sys.executable, "-m", "ludus.main"]
        run("git", "init", "--bare", "-b", "main", str(remote))
        run(*py, "init", "--repo", str(remote), "--root", str(game), "--no-token", env=env)
        world_dir = game / "saves" / "NEW"
        (world_dir / "region").mkdir(parents=True)
        (world_dir / "level.dat").write_bytes(b"dummy-level")
        (world_dir / "region" / "r.0.0.mca").write_bytes(b"region-data" * 32)
        out = run(*py, "list", env=env).stdout
        assert "NEW" in out, out
        run(*py, "backup", "--all", env=env)
        (game / "saves" / "NEW" / "_change.txt").write_text("v2", encoding="utf-8")
        run(*py, "backup", "--all", env=env)
        run(*py, "history", "--world", "1", env=env)
        run(*py, "restore", "--world", "1", env=env)
        restored = sorted((game / "saves").glob("NEW_restored_*"))
        assert restored and (restored[-1] / "level.dat").is_file() and (restored[-1] / "_change.txt").is_file()
        run("git", "clone", str(remote), str(other))
        (other / "other.txt").write_text("x", encoding="utf-8")
        run("git", "-C", str(other), "add", "-A")
        run("git", "-C", str(other), "-c", "user.name=Other", "-c", "user.email=o@l", "commit", "-m", "other")
        run("git", "-C", str(other), "push")
        (game / "saves" / "NEW" / "_local.txt").write_text("local", encoding="utf-8")
        p = run(*py, "backup", "--all", env=env, check=False)
        assert p.returncode == 1 and "远端仓库已被其他设备更新" in p.stdout, p.stdout
        run(*py, "backup", "--all", "--conflict-copy", env=env)
        # UI smoke test (all views)
        smoke = "import tkinter as tk; from ludus.ui.app import App; r=tk.Tk(); a=App(r); " \
                "[a._nav(v) for v in ('overview','worlds','history','settings','overview')]; r.update(); a._really_quit(); print('UI OK')"
        ui = run(sys.executable, "-c", smoke, env=env)
        assert "UI OK" in ui.stdout, ui.stdout
        # delete cloud copy (local files must remain)
        from ludus.application.app_service import AppService
        svc = AppService()
        w0 = svc.list_worlds()[0]
        local_level = w0.source / "level.dat"
        assert local_level.is_file()
        dres = svc.delete_cloud_world(w0)
        assert dres["changed"]
        assert local_level.is_file(), "local world was deleted!"
        assert not svc.sync_state(w0.key)["synced"]
        tree = run("git", "-C", str(remote), "ls-tree", "-r", "--name-only", "HEAD").stdout
        assert w0.repo_path + "/" not in tree, "cloud copy still exists"
        print("DELETE CLOUD OK")
        print("E2E ALL PASSED")


if __name__ == "__main__":
    main()
