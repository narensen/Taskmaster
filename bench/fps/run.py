#!/usr/bin/env python3
"""Frames a second of the built app in the desktop's own web view, on a hidden screen drawn by the real graphics card.

    npm run build --prefix web && python3 bench/fps/run.py            # 2560x1440 at 200 Hz, about 45 s
    python3 bench/fps/run.py --cpu                                    # as after a crash of the web view
    python3 bench/fps/run.py --json out.json

A frame has 5 ms at 200 Hz. `slow` counts frames that took longer than 17 ms. `cpu` is the web process's share of one core."""
import argparse, fcntl, json, os, shutil, subprocess, sys, tempfile, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ap = argparse.ArgumentParser()
ap.add_argument("--dist", default=str(HERE.parents[1] / "web/dist"))
ap.add_argument("--size", default="2560x1440"); ap.add_argument("--hz", type=int, default=200)
ap.add_argument("--cap60", action="store_true", help="WebKit's own 60 Hz timer, without the desktop app's vblank stand-in"); ap.add_argument("--cpu", action="store_true", help="paint on the processor, as after a crash"); ap.add_argument("--gpu", action="store_true", help=argparse.SUPPRESS); ap.add_argument("--json"); ap.add_argument("--shot"); ap.add_argument("--inside", action="store_true")
a = ap.parse_args()


def panel_mm():
    """The size of a connected screen, from its own description (EDID)."""
    for f in Path("/sys/class/drm").glob("*/edid"):
        e = f.read_bytes()
        if len(e) >= 128 and e[21] and e[22]: return str(e[21] * 10), str(e[22] * 10)
    return "0", "0"


def outside():
    turn = open(Path(tempfile.gettempdir(), "tm-fps.lock"), "w"); fcntl.flock(turn, fcntl.LOCK_EX)  # two at once would slow each other
    home = tempfile.mkdtemp(prefix="tm-fps-"); run = Path(home, "run"); run.mkdir(mode=0o700)
    env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS")}
    env.update(HOME=home, XDG_RUNTIME_DIR=str(run), XDG_CONFIG_HOME=home + "/c", XDG_DATA_HOME=home + "/d", XDG_CACHE_HOME=home + "/k", GSETTINGS_BACKEND="memory", NO_AT_BRIDGE="1",
               WEBKIT_SKIA_ENABLE_CPU_RENDERING="1" if a.cpu else "0", WEBKIT_SKIA_GPU_PAINTING_THREADS="0")
    if not a.cpu and Path("/proc/driver/nvidia/version").exists() and os.environ.get("WEBKIT_DISABLE_DMABUF_RENDERER") not in ("1", "true"):
        env.setdefault("WEBKIT_FORCE_DMABUF_RENDERER", "1")
        env.setdefault("GDK_GL", "always")
    # The desktop app sets the same three: see CALM_COLLECTOR in desktop/src-tauri/src/main.rs.
    for k, v in (("JSC_gcMaxHeapSize", "536870912"), ("JSC_collectionTimerMaxPercentCPU", "0.005"), ("JSC_numberOfGCMarkers", "3")): env.setdefault(k, v)
    if not a.cap60:
        subprocess.run(["cc", "-shared", "-fPIC", "-o", home + "/vblank.so", str(HERE / "vblank.c"), "-ldl"], check=True)
        env["TM_FPS_HZ"] = str(a.hz)
        env["TM_FPS_MM_W"], env["TM_FPS_MM_H"] = panel_mm()
    inner = " ".join([sys.executable, str(HERE / "run.py"), "--inside", "--dist", a.dist, "--size", a.size] + (["--json", str(Path(a.json).resolve())] if a.json else []) + (["--shot", str(Path(a.shot).resolve())] if a.shot else []))
    script = f"gnome-shell --headless --wayland --no-x11 --wayland-display=tmfps --virtual-monitor {a.size}@{a.hz} >{home}/shell.log 2>&1 & s=$!; for i in $(seq 60); do [ -S {run}/tmfps ] && break; sleep .2; done; sleep 2; WAYLAND_DISPLAY=tmfps GDK_BACKEND=wayland {"" if a.cap60 else f"LD_PRELOAD={home}/vblank.so"} {inner}; r=$?; kill -9 $s; exit $r"
    try:
        r = subprocess.run(["dbus-run-session", "--", "bash", "-c", script], env=env, timeout=110, stderr=open(os.environ["TM_FPS_LOG"], "w") if "TM_FPS_LOG" in os.environ else subprocess.DEVNULL, stdout=subprocess.PIPE, text=True)
        print("\n".join(l for l in r.stdout.splitlines() if "daemon" not in l and "Calendar" not in l))
        return r.returncode
    finally: shutil.rmtree(home, ignore_errors=True)


def inside():
    import gi
    gi.require_version("Gtk", "3.0"); gi.require_version("WebKit2", "4.1")
    from gi.repository import GLib, Gtk, WebKit2
    import importlib.util
    spec = importlib.util.spec_from_file_location("fps_site", HERE / "site.py"); site = importlib.util.module_from_spec(spec); spec.loader.exec_module(site)
    port = site.serve(Path(a.dist).resolve())
    ucm = WebKit2.UserContentManager(); ucm.register_script_message_handler("bench")
    add = lambda src, at: ucm.add_script(WebKit2.UserScript.new(src, WebKit2.UserContentInjectedFrames.TOP_FRAME, at, None, None))
    add("localStorage.setItem('taskmaster.token','bench');localStorage.setItem('taskmaster.next.theme','dark');", WebKit2.UserScriptInjectionTime.START)
    add((HERE / "drive.js").read_text(), WebKit2.UserScriptInjectionTime.END)
    view = WebKit2.WebView.new_with_user_content_manager(ucm)
    out, code, cpu = {"scenes": {}}, [1], {}
    tick = os.sysconf("SC_CLK_TCK")

    def used():
        total = 0
        for p in Path("/proc").glob("[0-9]*"):
            try:
                st = (p / "stat").read_text().rsplit(")", 1)
                if "WebKitWebProces" in st[0] and (p / "environ").read_bytes().find(os.environ["HOME"].encode()) >= 0: f = st[1].split(); total += int(f[11]) + int(f[12])
            except OSError: pass
        return total / tick

    def peak():
        """The most memory the page's process has held, in MB."""
        for p in Path("/proc").glob("[0-9]*"):
            try:
                if "WebKitWebProces" in (p / "stat").read_text() and (p / "environ").read_bytes().find(os.environ["HOME"].encode()) >= 0:
                    return int(next(l for l in (p / "status").read_text().splitlines() if l.startswith("VmHWM")).split()[1]) // 1024
            except (OSError, StopIteration): pass

    def heard(_, msg):
        m = json.loads(msg.get_js_value().to_string())
        if "mark" in m: cpu["at"] = (used(), time.time()); return
        if "scene" in m:
            u, t = cpu["at"]; m["cpu"] = round(100 * (used() - u) / (time.time() - t)); out["scenes"][m.pop("scene")] = m; return
        if m.get("done"): out["peak_mb"] = peak(); code[0] = 1 if "error" in out else 0; Gtk.main_quit(); return
        out.update(m)

    ucm.connect("script-message-received::bench", heard)
    view.connect("web-process-terminated", lambda *_: (out.update(error="the web process crashed"), Gtk.main_quit()))
    win = Gtk.Window(); win.set_decorated(False); win.fullscreen(); win.add(view); win.show_all()
    if os.environ.get("GDK_GL") == "always":
        import ctypes
        class _PyGBoxed(ctypes.Structure):
            _fields_ = [("ob_refcnt", ctypes.c_ssize_t), ("ob_type", ctypes.c_void_p), ("boxed", ctypes.c_void_p)]
        class _TimingsLayout(ctypes.Structure):
            _fields_ = [("ref_count", ctypes.c_uint32), ("_pad", ctypes.c_uint32), ("frame_counter", ctypes.c_int64), ("cookie", ctypes.c_uint64), ("frame_time", ctypes.c_int64), ("drawn_time", ctypes.c_int64), ("request_time", ctypes.c_int64), ("presentation_time", ctypes.c_int64), ("refresh_interval", ctypes.c_int64), ("predicted_presentation_time", ctypes.c_int64)]
        layout_ok = [True]
        def _sync_fc():
            gw = win.get_window()
            if not gw: return True
            fc = gw.get_frame_clock()
            def _after(clock):
                if not layout_ok[0]: return
                t = clock.get_current_timings()
                if t is None or t.get_refresh_interval() != 0: return
                mon = gw.get_display().get_monitor_at_window(gw)
                hz = mon.get_refresh_rate() if mon else 0
                if hz <= 60_000: return
                ptr = _PyGBoxed.from_address(id(t)).boxed
                raw = _TimingsLayout.from_address(ptr)
                if raw.frame_counter == t.get_frame_counter() and raw.frame_time == t.get_frame_time() and raw.presentation_time == t.get_presentation_time() and raw.refresh_interval == 0 and raw.predicted_presentation_time == t.get_predicted_presentation_time():
                    iv = 1_000_000_000 // hz
                    raw.refresh_interval = iv
                    if t.get_refresh_interval() != iv: layout_ok[0] = False
                else:
                    layout_ok[0] = False
            fc.connect("after-paint", _after)
            return False
        GLib.timeout_add(50, _sync_fc)
    view.load_uri(f"http://127.0.0.1:{port}/")
    if a.shot: GLib.timeout_add(7000, lambda: view.get_snapshot(WebKit2.SnapshotRegion.VISIBLE, 0, None, lambda v, r: v.get_snapshot_finish(r).write_to_png(a.shot)) and False)
    GLib.timeout_add_seconds(100, lambda: (out.update(error="too slow"), Gtk.main_quit()) and False)
    Gtk.main()
    scenes = out.pop("scenes")
    print(f"{'scene':14}" + "".join(f"{k:>8}" for k in ("fps", "p50", "p95", "p99", "worst", "slow", "cpu")))
    for n, r in scenes.items(): print(f"{n:14}" + "".join(f"{r[k]:>8}" for k in ("fps", "p50", "p95", "p99", "worst", "slow", "cpu")))
    print(json.dumps(out))
    if a.json: Path(a.json).write_text(json.dumps({**out, "scenes": scenes}, indent=1))
    return code[0]


sys.exit(inside() if a.inside else outside())
