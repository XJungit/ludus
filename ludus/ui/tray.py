"""Native Windows tray icon using ctypes only (no third-party packages).

The hidden window and its Win32 message loop live in a dedicated daemon thread,
so Tk never dispatches Win32 callbacks re-entrantly. The tray thread only pushes
action names onto a Queue; the Tk thread polls it while the window is hidden.
"""
from __future__ import annotations

import ctypes
import os
import queue
import sys
import threading
from pathlib import Path

WM_USER = 0x0400
WM_TRAYICON = WM_USER + 20
WM_APP_EXIT = WM_USER + 30
WM_LBUTTONUP = 0x0202
WM_LBUTTONDBLCLK = 0x0203
WM_RBUTTONUP = 0x0205
WM_NULL = 0x0000
NIM_ADD, NIM_DELETE = 0, 2
NIF_MESSAGE, NIF_ICON, NIF_TIP = 0x1, 0x2, 0x4
MF_STRING, MF_SEPARATOR = 0x0, 0x800
TPM_RIGHTBUTTON, TPM_BOTTOMALIGN = 0x0002, 0x0020
IDI_APPLICATION = 32512
IMAGE_ICON = 1
LR_LOADFROMFILE = 0x10


def _icon_file() -> Path | None:
    candidates = []
    meipass = getattr(sys, "_MEIPASS", None)
    if meipass:
        candidates.append(Path(meipass) / "assets" / "app.ico")
    candidates.append(Path(__file__).resolve().parents[2] / "assets" / "app.ico")
    for p in candidates:
        if p.is_file():
            return p
    return None


if os.name == "nt":
    from ctypes import wintypes

    LRESULT = ctypes.c_ssize_t
    WNDPROC = ctypes.WINFUNCTYPE(LRESULT, wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM)

    class WNDCLASSEXW(ctypes.Structure):
        _fields_ = [
            ("cbSize", wintypes.UINT),
            ("style", wintypes.UINT),
            ("lpfnWndProc", WNDPROC),
            ("cbClsExtra", ctypes.c_int),
            ("cbWndExtra", ctypes.c_int),
            ("hInstance", wintypes.HINSTANCE),
            ("hIcon", wintypes.HICON),
            ("hCursor", wintypes.HANDLE),
            ("hbrBackground", wintypes.HBRUSH),
            ("lpszMenuName", wintypes.LPCWSTR),
            ("lpszClassName", wintypes.LPCWSTR),
            ("hIconSm", wintypes.HICON),
        ]

    class GUID(ctypes.Structure):
        _fields_ = [
            ("Data1", wintypes.DWORD),
            ("Data2", wintypes.WORD),
            ("Data3", wintypes.WORD),
            ("Data4", wintypes.BYTE * 8),
        ]

    class NOTIFYICONDATAW(ctypes.Structure):
        _fields_ = [
            ("cbSize", wintypes.DWORD),
            ("hWnd", wintypes.HWND),
            ("uID", wintypes.UINT),
            ("uFlags", wintypes.UINT),
            ("uCallbackMessage", wintypes.UINT),
            ("hIcon", wintypes.HICON),
            ("szTip", wintypes.WCHAR * 128),
            ("dwState", wintypes.DWORD),
            ("dwStateMask", wintypes.DWORD),
            ("szInfo", wintypes.WCHAR * 256),
            ("uVersion", wintypes.UINT),
            ("szInfoTitle", wintypes.WCHAR * 64),
            ("dwInfoFlags", wintypes.DWORD),
            ("guidItem", GUID),
            ("hBalloonIcon", wintypes.HICON),
        ]


class TrayIcon:
    """Tray icon + native popup menu on a background Win32 message-loop thread."""

    def __init__(self, *, tooltip: str = "Ludus · 游戏存档库") -> None:
        self.actions: queue.Queue[str] = queue.Queue()
        self.available = False
        self.error: str | None = None
        self._hwnd = None
        self._thread: threading.Thread | None = None
        self._ready = threading.Event()
        self._tooltip = tooltip
        if os.name != "nt":
            self.error = "仅支持 Windows 托盘"
            self._ready.set()
            return
        self._thread = threading.Thread(target=self._run, daemon=True, name="ludus-tray")
        self._thread.start()
        self._ready.wait(timeout=2.5)

    def poll(self) -> str | None:
        try:
            return self.actions.get_nowait()
        except queue.Empty:
            return None

    def ping_show(self) -> None:
        """Testing helper: simulate a tray left-click."""
        hwnd = self._hwnd
        if hwnd and os.name == "nt":
            self._user32.PostMessageW(hwnd, WM_TRAYICON, 1, WM_LBUTTONUP)

    def _bind(self, u, k, s) -> None:
        k.GetModuleHandleW.argtypes = [wintypes.LPCWSTR]
        k.GetModuleHandleW.restype = wintypes.HINSTANCE
        u.DefWindowProcW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
        u.DefWindowProcW.restype = LRESULT
        u.RegisterClassExW.argtypes = [ctypes.POINTER(WNDCLASSEXW)]
        u.RegisterClassExW.restype = wintypes.ATOM
        u.CreateWindowExW.argtypes = [wintypes.DWORD, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.DWORD,
                                      ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
                                      wintypes.HWND, wintypes.HMENU, wintypes.HINSTANCE, wintypes.LPVOID]
        u.CreateWindowExW.restype = wintypes.HWND
        u.DestroyWindow.argtypes = [wintypes.HWND]
        u.DestroyWindow.restype = wintypes.BOOL
        u.UnregisterClassW.argtypes = [wintypes.LPCWSTR, wintypes.HINSTANCE]
        u.UnregisterClassW.restype = wintypes.BOOL
        u.LoadImageW.argtypes = [wintypes.HINSTANCE, wintypes.LPCWSTR, wintypes.UINT, ctypes.c_int, ctypes.c_int, wintypes.UINT]
        u.LoadImageW.restype = wintypes.HANDLE
        u.LoadIconW.argtypes = [wintypes.HINSTANCE, wintypes.LPCWSTR]
        u.LoadIconW.restype = wintypes.HICON
        u.DestroyIcon.argtypes = [wintypes.HICON]
        u.DestroyIcon.restype = wintypes.BOOL
        u.CreatePopupMenu.argtypes = []
        u.CreatePopupMenu.restype = wintypes.HMENU
        u.AppendMenuW.argtypes = [wintypes.HMENU, wintypes.UINT, ctypes.c_size_t, wintypes.LPCWSTR]
        u.AppendMenuW.restype = wintypes.BOOL
        u.TrackPopupMenu.argtypes = [wintypes.HMENU, wintypes.UINT, ctypes.c_int, ctypes.c_int, ctypes.c_int, wintypes.HWND, wintypes.LPVOID]
        u.TrackPopupMenu.restype = wintypes.BOOL
        u.DestroyMenu.argtypes = [wintypes.HMENU]
        u.DestroyMenu.restype = wintypes.BOOL
        u.GetCursorPos.argtypes = [ctypes.POINTER(wintypes.POINT)]
        u.GetCursorPos.restype = wintypes.BOOL
        u.SetForegroundWindow.argtypes = [wintypes.HWND]
        u.SetForegroundWindow.restype = wintypes.BOOL
        u.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
        u.PostMessageW.restype = wintypes.BOOL
        u.GetMessageW.argtypes = [ctypes.POINTER(wintypes.MSG), wintypes.HWND, wintypes.UINT, wintypes.UINT]
        u.GetMessageW.restype = wintypes.BOOL
        u.TranslateMessage.argtypes = [ctypes.POINTER(wintypes.MSG)]
        u.TranslateMessage.restype = wintypes.BOOL
        u.DispatchMessageW.argtypes = [ctypes.POINTER(wintypes.MSG)]
        u.DispatchMessageW.restype = LRESULT
        u.PostQuitMessage.argtypes = [ctypes.c_int]
        u.PostQuitMessage.restype = None
        s.Shell_NotifyIconW.argtypes = [wintypes.DWORD, ctypes.POINTER(NOTIFYICONDATAW)]
        s.Shell_NotifyIconW.restype = wintypes.BOOL

    def _run(self) -> None:
        u = self._user32 = ctypes.WinDLL("user32", use_last_error=True)
        k = self._kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        s = self._shell32 = ctypes.WinDLL("shell32", use_last_error=True)
        try:
            self._bind(u, k, s)
            self._class_name = f"LudusTrayWindow_{os.getpid()}_{threading.get_ident()}"
            self._wndproc_cb = WNDPROC(self._on_message)
            hinst = k.GetModuleHandleW(None)
            wc = WNDCLASSEXW()
            wc.cbSize = ctypes.sizeof(WNDCLASSEXW)
            wc.lpfnWndProc = self._wndproc_cb
            wc.hInstance = hinst
            wc.lpszClassName = self._class_name
            if not u.RegisterClassExW(ctypes.byref(wc)):
                raise OSError("RegisterClassExW failed: %s" % ctypes.get_last_error())
            hwnd = u.CreateWindowExW(0, self._class_name, "LudusTray", 0, 0, 0, 0, 0, None, None, hinst, None)
            if not hwnd:
                raise OSError("CreateWindowExW failed: %s" % ctypes.get_last_error())
            self._hwnd = hwnd
            self._icon = self._load_icon(u)
            nid = NOTIFYICONDATAW()
            nid.cbSize = ctypes.sizeof(NOTIFYICONDATAW)
            nid.hWnd = hwnd
            nid.uID = 1
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP
            nid.uCallbackMessage = WM_TRAYICON
            nid.hIcon = self._icon
            nid.szTip = self._tooltip
            if not s.Shell_NotifyIconW(NIM_ADD, ctypes.byref(nid)):
                raise OSError("Shell_NotifyIconW add failed: %s" % ctypes.get_last_error())
            self._nid = nid
            self.available = True
            self._ready.set()
            msg = wintypes.MSG()
            while True:
                got = u.GetMessageW(ctypes.byref(msg), None, 0, 0)
                if got == 0 or got == -1:
                    break
                u.TranslateMessage(ctypes.byref(msg))
                u.DispatchMessageW(ctypes.byref(msg))
        except Exception as exc:
            self.error = str(exc)
            self._ready.set()
        finally:
            try:
                if getattr(self, "_nid", None) is not None:
                    s.Shell_NotifyIconW(NIM_DELETE, ctypes.byref(self._nid))
            except Exception:
                pass
            try:
                if self._hwnd:
                    u.DestroyWindow(self._hwnd)
                    u.UnregisterClassW(getattr(self, "_class_name", ""), k.GetModuleHandleW(None))
            except Exception:
                pass
            self._hwnd = None
            self.available = False

    def _load_icon(self, u):
        path = _icon_file()
        if path is not None:
            icon = u.LoadImageW(None, str(path), IMAGE_ICON, 16, 16, LR_LOADFROMFILE)
            if icon:
                return icon
        return u.LoadIconW(None, ctypes.cast(ctypes.c_void_p(IDI_APPLICATION), wintypes.LPCWSTR))

    def _on_message(self, hwnd, msg, wparam, lparam):
        try:
            if msg == WM_TRAYICON:
                if lparam in (WM_LBUTTONUP, WM_LBUTTONDBLCLK):
                    self.actions.put("show")
                elif lparam == WM_RBUTTONUP:
                    self._popup_menu(hwnd)
                return 0
            if msg == WM_APP_EXIT:
                self._user32.PostQuitMessage(0)
                return 0
        except Exception:
            pass
        return self._user32.DefWindowProcW(hwnd, msg, wparam, lparam)

    def _popup_menu(self, hwnd) -> None:
        u = self._user32
        menu = u.CreatePopupMenu()
        u.AppendMenuW(menu, MF_STRING, 1, "打开主界面")
        u.AppendMenuW(menu, MF_STRING, 2, "立即检查并备份")
        u.AppendMenuW(menu, MF_SEPARATOR, 0, None)
        u.AppendMenuW(menu, MF_STRING, 3, "退出 Ludus")
        pt = wintypes.POINT()
        u.GetCursorPos(ctypes.byref(pt))
        u.SetForegroundWindow(hwnd)
        cmd = u.TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, None)
        u.PostMessageW(hwnd, WM_NULL, 0, 0)
        u.DestroyMenu(menu)
        if cmd == 1:
            self.actions.put("show")
        elif cmd == 2:
            self.actions.put("backup")
        elif cmd == 3:
            self.actions.put("quit")

    def remove(self) -> None:
        hwnd = self._hwnd
        if hwnd and os.name == "nt":
            try:
                self._user32.PostMessageW(hwnd, WM_APP_EXIT, 0, 0)
            except Exception:
                pass
        thread = self._thread
        if thread is not None and thread.is_alive():
            thread.join(timeout=1.5)
        self._thread = None
        self.available = False
        self._hwnd = None
