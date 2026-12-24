"""Probe: the parts of the app live and end as they should. A scratch install (its own ports, names, Run key) on a desktop of
its own that nobody sees, with a stand-in taskbar that keeps count of the tray icons (Windows 10 and 11, Python 3).
  live    start to the tray, the window opens and closes, one icon, back after Explorer started again, memory, Exit
  bad     each part ended or hung at a bad moment (window, plugin, tray program, engine, launcher), 25 times open and close:
          what starts again, what must not, and the count of processes, handles and threads before and after
  hang    a plugin, the launcher and the engine hang; each is waited for up to 3 minutes
  update  an installed 0.3.0 with its window open -> this version -> back -> a start into a half swapped folder
          (--old: the programs of 0.3.0; --new: these programs built as version 0.4.0)
  py -3 probes/s41-app-parts.py [live] [bad] [hang] [update --old <folder> --new <folder>] [--bin <folder>] [--scratch <folder>]
Exit 0 = pass, 1 = fail, 2 = unmeasured. Ends only what it started, by process id. bad and hang take about 10 minutes each.
"""
import argparse, ctypes as C, ctypes.wintypes as W, json, os, shutil, socket, struct, subprocess, sys, tempfile, threading, time, uuid, urllib.request, winreg
P = argparse.ArgumentParser(); T = tempfile.gettempdir()
P.add_argument('part', nargs='*', default=['live', 'bad']); P.add_argument('--old', default=''); P.add_argument('--new', default='')
P.add_argument('--bin', default=os.environ.get('PACELINE_BIN') or os.path.join(T, 'paceline-target', 'release'))
P.add_argument('--scratch', default=os.environ.get('PACELINE_PROBE_DIR') or os.path.join(T, 'paceline-probes'))
A = P.parse_args(); SCRATCH = A.scratch; REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
def run(*a, **kw): return subprocess.run(a, capture_output=True, text=True, creationflags=0x08000000, **kw)
u, k, ps = C.WinDLL('user32', use_last_error=True), C.WinDLL('kernel32', use_last_error=True), C.WinDLL('psapi', use_last_error=True)
class SI(C.Structure):
    _fields_ = [('cb', W.DWORD), ('r', W.LPWSTR), ('desktop', W.LPWSTR), ('title', W.LPWSTR)] + [(n, W.DWORD) for n in 'x y xs ys xc yc fill flags'.split()] + [('show', W.WORD), ('r2', W.WORD), ('r3', C.c_void_p), ('i', W.HANDLE), ('o', W.HANDLE), ('e', W.HANDLE)]
class PI(C.Structure):
    _fields_ = [('hp', W.HANDLE), ('ht', W.HANDLE), ('pid', W.DWORD), ('tid', W.DWORD)]
class MEM(C.Structure):
    _fields_ = [('cb', W.DWORD), ('pf', W.DWORD)] + [(n, C.c_size_t) for n in 'pws ws qpp qp qpnp qnp pagefile ppagefile private'.split()]
u.CreateDesktopW.restype = W.HANDLE
u.CreateDesktopW.argtypes = [W.LPCWSTR, C.c_void_p, C.c_void_p, W.DWORD, W.DWORD, C.c_void_p]
k.OpenProcess.restype = W.HANDLE
k.CreateJobObjectW.restype = W.HANDLE
k.CreateJobObjectW.argtypes = [C.c_void_p, W.LPCWSTR]
k.AssignProcessToJobObject.argtypes = [W.HANDLE, W.HANDLE]
k.SetInformationJobObject.argtypes = [W.HANDLE, C.c_int, C.c_void_p, W.DWORD]
k.CreateProcessW.argtypes = [W.LPCWSTR, W.LPWSTR, C.c_void_p, C.c_void_p, W.BOOL, W.DWORD, C.c_void_p, W.LPCWSTR, C.c_void_p, C.c_void_p]
u.PostMessageW.argtypes = [W.HWND, W.UINT, C.c_size_t, C.c_ssize_t]
u.EnumDesktopWindows.argtypes = [W.HANDLE, C.c_void_p, C.c_ssize_t]
u.SetThreadDesktop.argtypes = [W.HANDLE]
EP = C.WINFUNCTYPE(W.BOOL, W.HWND, C.c_ssize_t)
job = k.CreateJobObjectW(None, None)
buf = (C.c_byte * 144)()
C.c_uint32.from_buffer(buf, 16).value = 0x2000  # kill on close
assert k.SetInformationJobObject(job, 9, buf, 144)
class Desk:
    def __init__(s):
        s.name = 'PacelineT-' + uuid.uuid4().hex[:6]
        s.h = u.CreateDesktopW(s.name, None, None, 0, 0x10000000, None)
        assert s.h, C.get_last_error()
    def start(s, cmd, env=None, cwd=None, own_job=True):
        si, pi = SI(), PI(); si.cb = C.sizeof(SI); si.desktop = 'WinSta0\\' + s.name
        e = dict(os.environ); e.update(env or {})
        eb = C.create_unicode_buffer('\0'.join(f'{a}={b}' for a, b in e.items()) + '\0\0')
        c = C.create_unicode_buffer(cmd if isinstance(cmd, str) else ' '.join(f'"{x}"' for x in cmd))
        # suspended first, so it is in the job before it can start anything
        assert k.CreateProcessW(None, c, None, None, False, 0x4 | 0x400 | 0x4000 | 0x08000000, eb, cwd, C.byref(si), C.byref(pi)), C.get_last_error()
        if own_job: k.AssignProcessToJobObject(job, pi.hp)
        k.ResumeThread(pi.ht); k.CloseHandle(pi.ht); k.CloseHandle(pi.hp)
        return pi.pid
    def windows(s, pid=None, visible=True):
        r = []
        def cb(h, l):
            p = W.DWORD(); u.GetWindowThreadProcessId(h, C.byref(p)); t = C.create_unicode_buffer(256); u.GetWindowTextW(h, t, 256); c = C.create_unicode_buffer(256); u.GetClassNameW(h, c, 256)
            if (pid is None or p.value == pid) and (not visible or u.IsWindowVisible(h)): r.append((h, p.value, c.value, t.value))
            return True
        u.EnumDesktopWindows(s.h, EP(cb), 0)
        return r
    def close(s, h): u.PostMessageW(h, 0x10, 0, 0)
def mem(pid):
    h = k.OpenProcess(0x1000 | 0x10, False, pid)
    if not h: return None
    m = MEM(); m.cb = C.sizeof(MEM); ok = ps.GetProcessMemoryInfo(W.HANDLE(h), C.byref(m), m.cb); k.CloseHandle(W.HANDLE(h))
    return (round(m.private / 1048576, 1), round(m.ws / 1048576, 1)) if ok else None
def alive(pid):
    h = k.OpenProcess(0x1000, False, pid)
    if not h: return False
    c = W.DWORD(); k.GetExitCodeProcess(W.HANDLE(h), C.byref(c)); k.CloseHandle(W.HANDLE(h)); return c.value == 259
def handles(pid):
    h = k.OpenProcess(0x1000, False, pid); n = W.DWORD(); k.GetProcessHandleCount(W.HANDLE(h), C.byref(n)); k.CloseHandle(W.HANDLE(h)); return n.value
def end(pid):
    h = k.OpenProcess(1, False, pid)
    if h: k.TerminateProcess(W.HANDLE(h), 9); k.CloseHandle(W.HANDLE(h))
EXES = ['paceline.exe', 'paceline-engine.exe', 'paceline-fans.exe', 'paceline-recbox.exe', 'PacelineApp.exe']
WM_APP = 0x8000
u.DefWindowProcW.argtypes = [W.HWND, W.UINT, C.c_size_t, C.c_ssize_t]; u.DefWindowProcW.restype = C.c_ssize_t
u.CreateWindowExW.argtypes = [W.DWORD, W.LPCWSTR, W.LPCWSTR, W.DWORD, C.c_int, C.c_int, C.c_int, C.c_int, W.HWND, W.HANDLE, W.HANDLE, C.c_void_p]; u.CreateWindowExW.restype = W.HWND
WP = C.WINFUNCTYPE(C.c_ssize_t, W.HWND, W.UINT, C.c_size_t, C.c_ssize_t)
class WC(C.Structure):
    _fields_ = [('style', W.UINT), ('proc', WP), ('a', C.c_int), ('b', C.c_int), ('inst', W.HANDLE), ('icon', W.HANDLE), ('cur', W.HANDLE), ('bg', W.HANDLE), ('menu', W.LPCWSTR), ('name', W.LPCWSTR)]
class CDS(C.Structure):
    _fields_ = [('d', C.c_size_t), ('n', W.DWORD), ('p', C.c_void_p)]
class Taskbar(threading.Thread):
    """Shell_TrayWnd on the hidden desktop: icons by (window, id); every message in .log"""
    def __init__(s, d):
        super().__init__(daemon=True); s.d, s.icons, s.log, s.h, s.n = d, {}, [], None, 0; s.ready = threading.Event(); s.start(); s.ready.wait(5)
    def proc(s, h, m, w, l):
        if m == 0x4A:
            c = C.cast(l, C.POINTER(CDS)).contents
            if c.d == 1:
                b = C.string_at(c.p, c.n); sig, msg, size, hw, uid, fl = struct.unpack_from('<6I', b)
                tip = b[8 + 24:8 + 24 + 256].decode('utf-16le', 'ignore').split('\0')[0]
                key = (hw, uid); ok = 1
                if msg == 0:
                    if key in s.icons: ok = 0
                    else: s.icons[key] = tip
                elif msg == 1:
                    if key not in s.icons: ok = 0
                    elif fl & 4: s.icons[key] = tip
                elif msg == 2: ok = 1 if s.icons.pop(key, None) is not None else 0
                s.log.append((time.time(), {0: 'add', 1: 'mod', 2: 'del', 4: 'ver'}.get(msg, msg), key, tip if fl & 4 else '', ok)); return ok
            return 0
        if m == WM_APP: u.DestroyWindow(h); return 0
        if m == 2: u.PostQuitMessage(0); return 0
        return u.DefWindowProcW(h, m, w, l)
    def run(s):
        assert u.SetThreadDesktop(s.d.h), C.get_last_error()
        Taskbar.now = s  # one window class for the whole run: its messages go to the newest taskbar
        if not Taskbar.cb: Taskbar.cb = WP(lambda h, m, w, l: Taskbar.now.proc(h, m, w, l)); u.RegisterClassW(C.byref(WC(proc=Taskbar.cb, name='Shell_TrayWnd')))
        s.make()
    def make(s):
        s.h = u.CreateWindowExW(0, 'Shell_TrayWnd', 'taskbar', 0x80000000, 0, 0, 0, 0, None, None, None, None); s.ready.set()
        m = W.MSG()
        while u.GetMessageW(C.byref(m), None, 0, 0) > 0: u.DispatchMessageW(C.byref(m))
        # Explorer starts again: a new taskbar with no icon in it, and everyone is told
        if s.again:
            s.again = False; s.icons.clear(); s.make2()
    again, now, cb = False, None, None
    def make2(s):
        s.h = u.CreateWindowExW(0, 'Shell_TrayWnd', 'taskbar', 0x80000000, 0, 0, 0, 0, None, None, None, None)
        t = u.RegisterWindowMessageW('TaskbarCreated')
        for h, *_ in s.d.windows(visible=False): u.PostMessageW(h, t, 0, 0)
        m = W.MSG()
        while u.GetMessageW(C.byref(m), None, 0, 0) > 0: u.DispatchMessageW(C.byref(m))
        if s.again: s.again = False; s.icons.clear(); s.make2()
    def restart(s): s.again = True; u.PostMessageW(s.h, WM_APP, 0, 0)
def free():
    s = socket.socket(); s.bind(('127.0.0.1', 0)); p = s.getsockname()[1]; s.close(); return p
class PE(C.Structure):
    _fields_ = [('size', W.DWORD), ('use', W.DWORD), ('pid', W.DWORD), ('heap', C.c_size_t), ('mod', W.DWORD), ('threads', W.DWORD), ('ppid', W.DWORD), ('pri', C.c_long), ('fl', W.DWORD), ('exe', W.WCHAR * 260)]
def procs():
    k.CreateToolhelp32Snapshot.restype = W.HANDLE
    h = k.CreateToolhelp32Snapshot(2, 0); e = PE(); e.size = C.sizeof(PE); r = []
    ok = k.Process32FirstW(W.HANDLE(h), C.byref(e))
    while ok: r.append((e.pid, e.ppid, e.exe, e.threads)); ok = k.Process32NextW(W.HANDLE(h), C.byref(e))
    k.CloseHandle(W.HANDLE(h)); return r
def path(pid):
    h = k.OpenProcess(0x1000, False, pid)
    if not h: return ''
    b = C.create_unicode_buffer(1024); n = W.DWORD(1024); k.QueryFullProcessImageNameW(W.HANDLE(h), 0, b, C.byref(n)); k.CloseHandle(W.HANDLE(h)); return b.value
class Install:
    def __init__(s, name='live', cfg=None, exes=None):
        s.id = name + '-' + uuid.uuid4().hex[:6]; s.root = os.path.realpath(os.path.join(SCRATCH, s.id)); os.makedirs(s.root + '/data')
        for e in EXES: shutil.copy(os.path.join(exes or A.bin, e), s.root)
        s.view, s.bus = free(), free()
        c = {'view': {'port': s.view}, 'bus': {'port': s.bus}, 'restraint': {'enabled': False}, 'power': {'enabled': False}, 'hold': {'enabled': False}, 'learner': {'enabled': False}, 'memory': {'enabled': False}, 'update': {'auto': False}, 'collective': {'download_packs': False}}
        c.update(cfg or {}); json.dump(c, open(s.root + '/data/config.json', 'w'))
        json.dump({'pacelineOn': True, 'startWithWindows': False}, open(s.root + '/data/app.json', 'w'))
        s.key = 'HKCU\\Software\\PacelineProbeLive\\' + s.id
        s.env = {'PACELINE_INSTANCE': s.id, 'PACELINE_RUN_KEY': s.key + '\\Run', 'PACELINE_APPROVED_KEY': s.key + '\\Approved', 'PACELINE_GOV2_LOG': s.root + '\\none.log', 'PACELINE_FANS_DIR': s.root + '\\none', 'PACELINE_ROOT': ''}
        s.d = Desk(); s.bar = Taskbar(s.d)
    def app(s, *a): return s.d.start([s.root + '\\PacelineApp.exe', *a], s.env, s.root)
    def all(s): return [(p, pp, e, t) for p, pp, e, t in procs() if e.lower().startswith('paceline') and path(p).lower().startswith(s.root.lower())]
    def pids(s, exe, more=None):
        r = [(p, pp) for p, pp, e, t in s.all() if e.lower() == exe.lower()]
        return [p for p, _ in r]
    def hub(s): return next((p for h, p, c, t in s.d.windows(visible=False) if c.startswith('PacelineHub')), 0)
    def hubw(s): return next((h for h, p, c, t in s.d.windows(visible=False) if c.startswith('PacelineHub')), 0)
    def win(s): return next(((h, p) for h, p, c, t in s.d.windows() if c.startswith('PacelineWindow')), (0, 0))
    def msg(s, n, w=0): u.PostMessageW(s.hubw(), WM_APP + n, w, 0)
    def cmd(s, i): u.PostMessageW(s.hubw(), 0x111, i, 0)
    def engine(s):  # the engine itself: child of paceline.exe
        l = s.pids('paceline.exe'); return next((p for p, pp, e, t in s.all() if e == 'paceline-engine.exe' and pp in l), 0)
    def status(s):
        try: d = json.load(urllib.request.urlopen(f'http://127.0.0.1:{s.view}/api/status', timeout=2)); return d if d.get('status') else None
        except Exception: return None
    def signals(s):
        try: return json.load(urllib.request.urlopen(f'http://127.0.0.1:{s.bus}/signals', timeout=2))
        except Exception: return None
    def log(s):
        try: return open(s.root + '/data/app.log', encoding='utf8').read()
        except OSError: return ''
    def end(s):
        for _ in range(3):
            for p, *_x in s.all(): end(p)
            time.sleep(0.3)
        run('reg', 'delete', s.key, '/f'); shutil.rmtree(s.root, True)
        try: winreg.DeleteKey(winreg.HKEY_CURRENT_USER, r'Software\PacelineProbeLive')  # (only when no other run has a key in it)
        except OSError: pass
def wait(f, secs, step=0.1):
    t = time.time()
    while time.time() - t < secs:
        r = f()
        if r: return r
        time.sleep(step)
    return f()
RES = []
def row(ok, what, more=''):
    RES.append((bool(ok), what)); print(('ok   ' if ok else 'FAIL ') + what + (f'  [{more}]' if more != '' else ''), flush=True)
def done():
    bad = [w for o, w in RES if not o]; print(f'{len(RES) - len(bad)} of {len(RES)} ok' + (': ' + '; '.join(bad) if bad else '')); sys.exit(1 if bad else 0)
nt = C.WinDLL('ntdll')
def susp(pid, on):
    h = W.HANDLE(k.OpenProcess(0x800, False, pid)); (nt.NtSuspendProcess if on else nt.NtResumeProcess)(h); k.CloseHandle(h)
def count(i): return {e: sum(1 for _, _, x, _ in i.all() if x == e) for e in EXES}
FULL = {'paceline.exe': 1, 'paceline-engine.exe': 2, 'paceline-fans.exe': 1, 'paceline-recbox.exe': 1, 'PacelineApp.exe': 1}
def rest(i): return {(e, n): (handles(p), t) for n, (p, pp, e, t) in enumerate(sorted(i.all(), key=lambda x: (x[2], x[0])))}
def least(i, pid):  # its threads at rest: a request on the bus has one of its own for a moment
    n = 99
    for _ in range(40): n = min(n, next((t for p, _, _, t in i.all() if p == pid), 99)); time.sleep(0.2)
    return n
def live():
    i = Install('live')
    try:
        t = time.time(); i.app('--tray')
        row(wait(lambda: len(i.bar.icons) == 1, 10), 'one tray icon', f'{time.time() - t:.2f} s')
        row(wait(lambda: i.engine(), 15), 'the engine runs', f'{time.time() - t:.2f} s')
        row(wait(lambda: (i.status() or {}).get('status', {}).get('modes'), 30), 'the engine answers with data', f'{time.time() - t:.2f} s')
        row(wait(lambda: len((i.signals() or {}).get('plugins', {})) >= 3, 15), 'plugins on the bus', (i.signals() or {}).get('running'))
        row(i.win() == (0, 0), 'no window')
        print(i.all()); time.sleep(16)
        m = {f'{e} {p}': mem(p) for p, pp, e, th in i.all()}
        print(m); print('SUM private, ws MB', round(sum(x[0] for x in m.values()), 1), round(sum(x[1] for x in m.values()), 1))
        row('acting' in str(i.bar.icons) or 'watching' in str(i.bar.icons), 'the tooltip tells the state', list(i.bar.icons.values()))
        t = time.time(); i.app(); h = wait(lambda: i.win()[0], 10, 0.02)
        row(h, 'a second start opens the window', f'{time.time() - t:.2f} s'); time.sleep(4)
        w = i.win()[1]; print('window private, ws', mem(w), 'handles', handles(w))
        row(len(i.bar.icons) == 1 and len(i.pids('PacelineApp.exe')) == 2, 'still one icon, two app processes', i.pids('PacelineApp.exe'))
        i.d.close(h); row(wait(lambda: len(i.pids('PacelineApp.exe')) == 1, 5), 'closing the window ends its process')
        i.bar.restart(); row(wait(lambda: len(i.bar.icons) == 1, 6), 'the icon is back after Explorer started again')
        e = i.engine(); t = time.time(); i.msg(4)
        row(wait(lambda: not i.all(), 40), 'Exit ends everything', f'{time.time() - t:.2f} s, left {i.all()}')
        row(not i.bar.icons, 'no icon left')
    finally: i.end()
def bad():
    i = Install('bad')
    try:
        i.app('--tray'); row(wait(lambda: count(i) == FULL and (i.status() or {}).get('status', {}).get('modes'), 30), 'all parts run', count(i)); time.sleep(12)
        # open and close, again and again
        hub = i.hub(); eng = i.engine(); slow = 0
        def once():
            t = time.time(); i.app(); h = wait(lambda: i.win()[0], 10, 0.02); d = time.time() - t
            time.sleep(0.8); i.d.close(h); ok = wait(lambda: len(i.pids('PacelineApp.exe')) == 1, 8); return d if ok and h else 99
        for _ in range(3): once()
        time.sleep(3); a = (handles(hub), handles(eng), mem(hub)[0]); ta = least(i, hub)
        ds = [once() for _ in range(25)]; time.sleep(3)
        b = (handles(hub), handles(eng), mem(hub)[0]); tb = least(i, hub)
        row(max(ds) < 1.5, '25 times open and close', f'slowest open {max(ds):.2f} s')
        row(b[0] <= a[0] + 3 and b[1] <= a[1] + 8 and tb <= ta and b[2] <= a[2] + 1.0, 'no growth: hub handles, engine handles, hub private MB', f'{a} -> {b}, hub threads at rest {ta} -> {tb}')
        row(count(i) == FULL and i.engine() == eng, 'the same engine, no process more', count(i))
        # taskkill without /F: a close message to the tray program
        u.PostMessageW(i.hubw(), 0x10, 0, 0); time.sleep(2)
        row(i.hub() == hub and [x for x in i.bar.icons if u.IsWindow(W.HWND(x[0]))], 'a close message leaves the tray icon and its window')
        # the window ended by force while open
        i.app(); w = wait(lambda: i.win()[1], 5, 0.02); time.sleep(1); end(w); t = time.time()
        row(wait(lambda: i.win()[1] not in (0, w), 16), 'a window ended by force comes back', f'{time.time() - t:.0f} s'); row(i.engine() == eng, 'the engine did not notice')
        # the window hangs
        w = i.win()[1]; susp(w, True); t = time.time()
        row(wait(lambda: not alive(w), 70), 'a window that hangs is ended', f'{time.time() - t:.0f} s')
        row(wait(lambda: i.win()[1] not in (0, w), 40), 'and opened again after a longer wait', f'{time.time() - t:.0f} s'); i.d.close(i.win()[0]); time.sleep(1)
        # a plugin ended by force
        f = i.pids('paceline-fans.exe')[0]; end(f); t = time.time()
        row(wait(lambda: any(p != f for p in i.pids('paceline-fans.exe')), 35), 'a plugin ended by force is started again', f'{time.time() - t:.0f} s')
        # the tray program ended by force, with the window open
        i.app(); w = wait(lambda: i.win()[1], 5); kids = i.pids('paceline-fans.exe') + i.pids('paceline-recbox.exe') + [w]
        eng = i.engine(); end(hub); t = time.time()
        row(wait(lambda: not any(alive(p) for p in kids), 3), 'the tray program ended by force: its plugins and window end with it', f'{time.time() - t:.1f} s')
        row(i.engine() == eng, 'the engine goes on')
        row(wait(lambda: i.hub() not in (0, hub), 40), 'the launcher brings the tray program back', f'{time.time() - t:.0f} s'); time.sleep(4)
        row(len(i.bar.icons) == 1, 'one tray icon, the old one taken away', [x[1:3] for x in i.bar.log if x[1] != 'mod'][-4:]); row(count(i) == FULL, 'the parts are complete again', count(i))
        # the tray program hangs
        hub = i.hub(); susp(hub, True); t = time.time()
        row(wait(lambda: not alive(hub), 110), 'a tray program that hangs is ended', f'{time.time() - t:.0f} s')
        row(wait(lambda: i.hub() not in (0, hub), 60) and len(i.bar.icons) == 1 or wait(lambda: len(i.bar.icons) == 1, 5), 'and started again, one icon', f'{time.time() - t:.0f} s'); row(i.engine() == eng, 'the engine goes on')
        time.sleep(12)
        # the engine ended by force
        eng = i.engine(); end(eng); t = time.time()
        row(wait(lambda: i.engine() not in (0, eng), 25), 'an engine ended by force is started again', f'{time.time() - t:.0f} s')
        # the launcher ended by force: the engine undoes and ends, the tray program starts the chain again
        time.sleep(5); eng = i.engine(); l = i.pids('paceline.exe')[0]; end(l); t = time.time()
        row(wait(lambda: not alive(eng), 15), 'its launcher gone: the engine ends too', f'{time.time() - t:.0f} s')
        row(wait(lambda: i.engine() not in (0, eng), 60), 'the tray program starts the engine again', f'{time.time() - t:.0f} s')
        row(wait(lambda: count(i) == FULL, 10), 'the parts are complete', count(i))
        # stopped by the owner's command: nobody starts it again
        d = i.root + '/state'; open(d + '/stop-asked', 'w').write('x 1'); open(d + '/stop', 'w').write('stop')
        row(wait(lambda: not i.pids('paceline-engine.exe'), 20), 'paceline stop ends the engine'); time.sleep(35)
        row(not i.pids('paceline-engine.exe') and i.hub(), 'and it stays stopped', count(i))
        i.cmd(3); wait(lambda: 'Paceline is off' in i.log(), 20); time.sleep(0.5); i.cmd(3)  # off, on
        row(wait(lambda: i.engine(), 40), 'Paceline on from the tray menu starts it')
        i.msg(4); row(wait(lambda: not i.all(), 40), 'Exit ends everything', i.all()); time.sleep(12); row(not i.all() and not i.bar.icons, 'and nothing comes back')
    finally: i.end()
def hang():
    i = Install('hang')
    try:
        i.app('--tray'); row(wait(lambda: i.engine() and i.status() and len((i.signals() or {}).get('plugins', {})) >= 3, 30), 'all parts run'); time.sleep(10); hub = i.hub()
        f = i.pids('paceline-fans.exe')[0]; susp(f, True); t = time.time()
        row(wait(lambda: not alive(f), 240, 1), 'a plugin that hangs is ended', f'{time.time() - t:.0f} s'); row(wait(lambda: any(p != f for p in i.pids('paceline-fans.exe')), 40), 'and started again', f'{time.time() - t:.0f} s')
        l, e = i.pids('paceline.exe')[0], i.engine(); susp(l, True); t = time.time()
        row(wait(lambda: not alive(l), 230, 1), 'a launcher that hangs is ended', f'{time.time() - t:.0f} s'); row(wait(lambda: not alive(e), 20), 'its engine undoes everything and ends too')
        row(wait(lambda: i.engine() not in (0, e), 70), 'both are started again', f'{time.time() - t:.0f} s'); time.sleep(8)
        e = i.engine(); susp(e, True); t = time.time()
        row(wait(lambda: not alive(e), 230, 1), 'an engine that hangs is ended', f'{time.time() - t:.0f} s'); row(wait(lambda: i.engine() not in (0, e), 40), 'and started again', f'{time.time() - t:.0f} s')
        row(i.hub() == hub and len(i.bar.icons) == 1, 'the tray program never stopped, one icon')
        i.msg(4); row(wait(lambda: not i.all(), 40), 'Exit ends everything')
    finally: i.end()
def same(a, b): return os.path.exists(a) and os.path.exists(b) and open(a, 'rb').read() == open(b, 'rb').read()
def post(i, p):
    r = urllib.request.Request(f'http://127.0.0.1:{i.view}{p}', method='POST', headers={'X-Paceline': '1'}, data=b''); return urllib.request.urlopen(r, timeout=5).status
def update():
    V3, V4 = A.old.rstrip("/\\") + "/", A.new.rstrip("/\\") + "/"
    i = Install('update', exes=V3); os.environ.update({'PACELINE_KEY_PASS': 'probe passphrase 123'})
    key = i.root + '/../' + i.id + '.key'; rel = os.path.realpath(i.root + '-rel')
    run(V4 + 'paceline.exe', 'keygen', key); pub = json.load(open(key))['public_key']
    r = run('powershell', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', os.path.join(REPO, 'scripts', 'release.ps1'), '-Version', '0.4.0', '-Test', '-Key', os.path.realpath(key), '-Bin', os.path.realpath(V4), '-Out', rel)
    row(os.path.exists(rel + '/release.json') and len(json.load(open(rel + '/release.json', encoding='utf8'))['files']) == 6, 'a signed release of six programs, no .NET in it', r.stdout.strip()[-200:] + r.stderr[-300:])
    c = json.load(open(i.root + '/data/config.json')); c['update'] = {'auto': False, 'public_key': pub}; json.dump(c, open(i.root + '/data/config.json', 'w'))
    i.env['PACELINE_UPDATE_FEED'] = 'file:///' + rel.replace('\\', '/') + '/feed.json'
    json.dump({'pacelineOn': True}, open(i.root + '/data/app.json', 'w'))
    RUNK = i.key + '\\Run'
    def runval(): return run('reg', 'query', RUNK, '/v', 'Paceline').stdout.strip().splitlines()[-1:]
    st = lambda: json.load(open(i.root + '/state/update.json', encoding='utf-8-sig')) if os.path.exists(i.root + '/state/update.json') else {}
    appv = lambda: 'rust' if same(i.root + '/PacelineApp.exe', V4 + 'PacelineApp.exe') else 'wpf' if same(i.root + '/PacelineApp.exe', V3 + 'PacelineApp.exe') else '?'
    def apps(): return i.pids('PacelineApp.exe')
    def titled(): return [x for x in i.d.windows() if x[3] == 'Paceline' and x[1] in apps()]
    try:
        e = dict(os.environ); e.update(i.env); e.pop('PACELINE_ROOT', None); r = run(i.root + '/paceline.exe', 'install', env=e)
        row(r.returncode == 0 and 'PacelineApp.exe' in str(runval()), 'version 0.3.0 installed, starts with Windows', (r.stdout + r.stderr).strip()[-160:])
        i.app(); row(wait(lambda: titled() and i.engine() and i.status(), 90), 'the 0.3.0 window is open, its engine runs', appv()); time.sleep(5)
        old = apps(); row(post(i, '/api/update/check') == 200 and wait(lambda: st().get('ready') == '0.4.0', 60), 'its own updater takes the release', st().get('ready'))
        post(i, '/api/update/apply'); t = time.time()
        row(wait(lambda: st().get('current') == '0.4.0' and not st().get('pending'), 150, 1), 'the new version runs and is proven', f'{time.time() - t:.0f} s')
        row(wait(lambda: appv() == 'rust' and not any(alive(p) for p in old), 60, 0.5), 'the 0.3.0 app made room for the new one', f'{time.time() - t:.0f} s')
        row(wait(lambda: i.win()[0] and len(apps()) == 2, 30), 'the window is open again, now the new one'); time.sleep(8)
        row(len(i.bar.icons) == 1, 'one tray icon', list(i.bar.icons.values())); row(len(i.pids('paceline-fans.exe')) == 1 and i.engine(), 'one set of plugins, one engine')
        row(all(same(i.root + '/' + x, V4 + x) for x in EXES), 'every program in the install folder is the new one')
        row('PacelineApp.exe" --tray' in str(runval()), 'Start with Windows still points at the app', runval())
        row(not any('dotnet' in e.lower() or 'coreclr' in e.lower() for _, _, e, _ in i.all()), 'no .NET process of ours')
        print('stop, started by the sign-in entry'); i.msg(4); row(wait(lambda: not i.all(), 40), 'Exit'); i.app('--tray')
        row(wait(lambda: len(i.bar.icons) == 1 and i.status(), 40) and i.win() == (0, 0), 'the sign-in entry starts the new one in the tray'); time.sleep(5)
        # back to 0.3.0, from the tray
        post(i, '/api/update/rollback'); t = time.time()
        row(wait(lambda: st().get('current') == '0.3.0', 60, 0.5) is not None and st().get('current') == '0.3.0', 'gone back', st())
        row(wait(lambda: appv() == 'wpf' and len(apps()) == 1 and not i.hub(), 60, 0.5), 'the 0.3.0 app is back in place and runs', f'{time.time() - t:.0f} s'); time.sleep(6)
        row(len(i.bar.icons) == 1, 'one tray icon', list(i.bar.icons.values())); row(i.engine() and 'PacelineApp.exe" --tray' in str(runval()), 'its engine runs, the sign-in entry is right')
        # a start while the update is swapping the files: the folder is half old, half new
        for p, *_ in i.all(): end(p)
        i.bar.icons.clear()  # an app of 0.3.0 that is killed leaves its icon until the mouse passes over it
        time.sleep(1); u = st(); u.update({'current': '0.4.0', 'previous': '0.3.0', 'pending': None, 'bad': []}); json.dump({a: b for a, b in u.items() if b is not None}, open(i.root + '/state/update.json', 'w'))
        shutil.copy(V4 + 'paceline.exe', i.root); shutil.copy(V4 + 'PacelineApp.exe', i.root + '/PacelineApp.exe.new'); hold = open(i.root + '/paceline-fans.exe', 'rb')
        i.app('--tray'); i.app('--tray')
        row(wait(lambda: appv() == 'rust' and i.hub() and i.engine(), 60, 0.5), 'two starts into a half swapped folder: the new version runs', i.log()[-300:]); time.sleep(35); hold.close()
        row(len(i.bar.icons) == 1 and len(apps()) == 1, 'one app, one icon', apps()); row(wait(lambda: all(same(i.root + '/' + x, V4 + x) for x in EXES), 45, 1), 'the folder is whole')
        i.msg(4); row(wait(lambda: not i.all(), 40), 'Exit ends everything')
    finally:
        i.end(); shutil.rmtree(rel, True); os.path.exists(key) and os.remove(key)
need = [os.path.join(A.bin, e) for e in EXES] if {'live', 'bad', 'hang'} & set(A.part) else []
need += [os.path.join(d, 'PacelineApp.exe') for d in (A.old, A.new)] if 'update' in A.part else []
gone = [f for f in need if not os.path.exists(f)]
if gone: print('unmeasured: missing', gone[0]); sys.exit(2)
for n in A.part: {'live': live, 'bad': bad, 'hang': hang, 'update': update}[n]()
done()
