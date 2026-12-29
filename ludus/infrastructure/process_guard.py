"""Fast detection of running Minecraft processes (Toolhelp snapshot, no subprocess on the fast path)."""
from __future__ import annotations

import os

TARGET_IMAGES = {"javaw.exe"}
_API = None


def _win32_api():
    """Build and cache ctypes function/struct definitions once per process."""
    global _API
    if _API is not None:
        return _API
    import ctypes
    from ctypes import wintypes

    class PROCESSENTRY32W(ctypes.Structure):
        _fields_ = [
            ("dwSize", wintypes.DWORD),
            ("cntUsage", wintypes.DWORD),
            ("th32ProcessID", wintypes.DWORD),
            ("th32DefaultHeapID", ctypes.c_void_p),
            ("th32ModuleID", wintypes.DWORD),
            ("cntThreads", wintypes.DWORD),
            ("th32ParentProcessID", wintypes.DWORD),
            ("pcPriClassBase", wintypes.LONG),
            ("dwFlags", wintypes.DWORD),
            ("szExeFile", wintypes.WCHAR * 260),
        ]

    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.CreateToolhelp32Snapshot.argtypes = [wintypes.DWORD, wintypes.DWORD]
    kernel32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
    kernel32.Process32FirstW.argtypes = [wintypes.HANDLE, ctypes.POINTER(PROCESSENTRY32W)]
    kernel32.Process32FirstW.restype = wintypes.BOOL
    kernel32.Process32NextW.argtypes = [wintypes.HANDLE, ctypes.POINTER(PROCESSENTRY32W)]
    kernel32.Process32NextW.restype = wintypes.BOOL
    kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    kernel32.CloseHandle.restype = wintypes.BOOL
    _API = (ctypes, kernel32, PROCESSENTRY32W)
    return _API


def _win32_javaw_pids() -> list[int]:
    ctypes, kernel32, PROCESSENTRY32W = _win32_api()
    TH32CS_SNAPPROCESS = 0x00000002
    INVALID_HANDLE_VALUE = ctypes.c_void_p(-1).value

    snap = kernel32.CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
    if not snap or snap == INVALID_HANDLE_VALUE:
        raise OSError("CreateToolhelp32Snapshot failed")
    pids: list[int] = []
    try:
        entry = PROCESSENTRY32W()
        entry.dwSize = ctypes.sizeof(PROCESSENTRY32W)
        if kernel32.Process32FirstW(snap, ctypes.byref(entry)):
            while True:
                if entry.szExeFile.lower() in TARGET_IMAGES:
                    pids.append(int(entry.th32ProcessID))
                if not kernel32.Process32NextW(snap, ctypes.byref(entry)):
                    break
    finally:
        kernel32.CloseHandle(snap)
    return pids


def is_game_running() -> list[int]:
    """Return PIDs of javaw.exe processes. Uses Win32 snapshot; falls back to tasklist."""
    if os.name != "nt":
        return []
    try:
        return _win32_javaw_pids()
    except Exception:
        pass
    try:
        import re
        import subprocess
        flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
        out = subprocess.run(
            ["tasklist", "/FI", "IMAGENAME eq javaw.exe", "/FO", "CSV", "/NH"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            creationflags=flags, timeout=5,
        ).stdout
        pids = []
        for line in out.splitlines():
            m = re.match(r"\"javaw\.exe\",\"(\d+)\"", line.strip())
            if m:
                pids.append(int(m.group(1)))
        return pids
    except Exception:
        return []
