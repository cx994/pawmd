"""Idle CPU and wakeups of Quiet against other Markdown apps, scene by scene (#497). macOS.

  python3 tools/perf/idle_compare.py --out <dir> --doc <file.md> \
      --app quiet=<Quiet test copy .app> --app marktext=<MarkText.app> ... [--scenes front key covered hidden sidebar]

Every app opens the same document and is left alone. Each scene is measured for --seconds
(default 60) after --settle seconds:

  front    the window on screen, the app not frontmost (no caret blinks: nothing is focused)
  key      the same, but the app believes it is frontmost and its window key, so a caret blinks
  covered  the window behind another (an opaque window of this script's over it)
  hidden   the app hidden (Cmd-H)
  sidebar  Quiet only: `front` with a library of one folder of 10,000 notes open in the sidebar
A minimized window is not measured here: its genie animation would cross the user's screens.
AppKit reports it to the app as it reports `covered` and `hidden` (the window is occluded).

What is measured, over all of an app's processes (its children and the XPC services it is
responsible for, such as WebKit's web content process):
  cpu      CPU time / wall time, 100% = one core
  wakeups  idle and interrupt wakeups per second (what keeps a core from sleeping; `top`'s IDLEW)
  locked   present (true) when the screen was locked at either end: the window was not on screen
  frames   with --frames: frames the main process handed to the GPU (Metal), per second; Quiet
           only (Chromium and WebKit draw in other processes). Off by default: counting adds
           work to each frame of the measured app, and no other app carries that.

The windows never show in the middle of the user's screens and never take focus: qperf.dylib
(tools/perf/launch) pins every window to the outer edge of the rightmost display and drives the
window states through a fifo (`QPERF_CMD`); winguard kills an app whose window strays. An app is
injected only after an ad-hoc re-signing without the hardened runtime (launch/mkbundle.sh for
Quiet; `codesign --force --deep --sign -` for a copy of another app). Quiet gets a temporary
library (`QUIET_MD_HOME`), update checks and telemetry off. Other apps run with their own settings
folders, which the caller deletes afterwards.
"""
import argparse
import ctypes
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
LAUNCH = HERE / 'launch'
SCENES = ['front', 'key', 'covered', 'hidden', 'sidebar']
ENV = []
FRAMES = []

libc = ctypes.CDLL(None)
libproc = ctypes.CDLL('/usr/lib/libproc.dylib')
responsible = libc.responsibility_get_pid_responsible_for_pid
responsible.restype, responsible.argtypes = ctypes.c_int, [ctypes.c_int]
_tb = (ctypes.c_uint32 * 2)()
libc.mach_timebase_info(ctypes.byref(_tb))
TICK = _tb[0] / _tb[1] / 1e9


def rusage(pid):
    """(cpu seconds, wakeups) of one process, or None once it is gone."""
    v = (ctypes.c_uint64 * 24)()  # rusage_info_v2: 16-byte uuid, then uint64 counters
    if libproc.proc_pid_rusage(pid, 2, ctypes.byref(v)):
        return None
    return (v[2] + v[3]) * TICK, v[4] + v[5]


def screen_locked():
    """A locked screen counts every window as hidden: such a row says nothing about `front`/`key`."""
    return '"CGSSessionScreenIsLocked"=Yes' in subprocess.run(['ioreg', '-n', 'Root', '-d1'], capture_output=True, text=True).stdout


def processes():
    return {int(pid): (int(ppid), comm) for pid, ppid, comm in
            (l.split(None, 2) for l in subprocess.check_output(['ps', '-axo', 'pid=,ppid=,comm='], text=True).splitlines())}


def family(root, before):
    """root, its descendants, and the WebKit XPC services started for it (they are children of
    launchd and inherit the launcher's responsibility, so: new since `before`, same responsible
    process as root)."""
    rows = processes()
    kids = {}
    for pid, (ppid, _) in rows.items():
        kids.setdefault(ppid, []).append(pid)
    who = responsible(root)
    seeds = [root] + [pid for pid, (ppid, comm) in rows.items()
                      if pid not in before and ppid == 1 and 'com.apple.WebKit.' in comm and responsible(pid) == who]
    out, todo = set(), seeds
    while todo:
        p = todo.pop()
        if p in out: continue
        out.add(p)
        todo += kids.get(p, [])
    return sorted(out)


def tool(out, name, src, flags):
    exe = out / 'bin' / name
    if not exe.exists() or exe.stat().st_mtime < src.stat().st_mtime:
        exe.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(['clang', '-O2', *flags, str(src), '-o', str(exe)], check=True)
    return exe


def frames_in(log, t0, t1):
    """Frames committed between two qperf times (ms since exec)."""
    n = 0
    for line in log.read_text(errors='replace').splitlines():
        if line.startswith('qperf commit '):
            t = float(line.split(' t=')[1].split()[0])
            n += t0 <= t < t1
    return n


def qtime(log, word):
    """qperf time (ms) of the last `qperf cmd <word>` line."""
    t = None
    for line in log.read_text(errors='replace').splitlines():
        if line.startswith(f'qperf cmd {word} '):
            t = float(line.split(' t=')[1])
    return t


def sidebar_library(work):
    lib = work / 'sidebar-library'
    folder = lib / 'Inbox'
    folder.mkdir(parents=True)
    for i in range(10000):
        (folder / f'Note {i:05}.md').write_text(f'# Note {i}\n\nPlain text.\n')
    return lib


def quiet_library(work, doc):
    lib = work / 'library'
    (lib / '.quiet').mkdir(parents=True)
    shutil.copy(doc, lib / doc.name)
    return lib


def prefs(lib):
    (lib / '.quiet').mkdir(parents=True, exist_ok=True)
    (lib / '.quiet/preferences.json').write_text(json.dumps({'seen_version': '9.9.9', 'auto_update': False}))


def launch(app, label, scene, doc, work, tools):
    exe = app / 'Contents/MacOS' / subprocess.check_output(['/usr/libexec/PlistBuddy', '-c', 'Print CFBundleExecutable', str(app / 'Contents/Info.plist')], text=True).strip()
    fifo = work / 'cmd'
    os.mkfifo(fifo)
    env = {k: v for k, v in os.environ.items() if not k.startswith(('FDL_', 'QPERF_', 'QUIET_'))}
    env.update(QPERF_LOG=str(work / 'qperf.log'), QPERF_FRONT='1', QPERF_CMD=str(fifo), QPERF_CAPTURE='0', QPERF_FRAMES='1' if FRAMES else '0',
               DYLD_INSERT_LIBRARIES=str(tools['dylib']), QUIET_NO_TELEMETRY='1', DO_NOT_TRACK='1')
    env.update(dict(e.split('=', 1) for e in ENV))
    argv = [str(exe)]
    if label.startswith('quiet'):
        lib = sidebar_library(work) if scene == 'sidebar' else quiet_library(work, doc)
        prefs(lib)
        env.update(QUIET_MD_HOME=str(lib), QUIET_MD_LOG_DIR=str(work / 'logs'))
        argv += ['-ApplePersistenceIgnoreState', 'YES']
        if scene != 'sidebar':
            argv.append(str(lib / doc.name))
    else:
        argv.append(str(doc))
    out = (work / 'app.log').open('w')
    p = subprocess.Popen(argv, env=env, stdout=out, stderr=out, cwd=work)
    return p, fifo


def measure(pids_of, seconds):
    def snap():
        total = {}
        for pid in pids_of():
            r = rusage(pid)
            if r: total[pid] = r
        return time.monotonic(), total
    t0, a = snap()
    time.sleep(seconds)
    t1, b = snap()
    cpu = sum(b[p][0] - a.get(p, (0, 0))[0] for p in b)
    wk = sum(b[p][1] - a.get(p, (0, 0))[1] for p in b)
    return dict(cpu=round(100 * cpu / (t1 - t0), 3), wakeups=round(wk / (t1 - t0), 1), procs=len(b))


def one(args, label, app, scene, tools):
    work = Path(tempfile.mkdtemp(prefix=f'idle-{label}-{scene}-', dir=args.out))
    before = set(processes())
    p, fifo = launch(app, label, scene, args.doc, work, tools)
    guard = subprocess.Popen([str(tools['winguard']), str(p.pid), str(args.settle + args.seconds + 40)], stdout=subprocess.PIPE, text=True)
    cover = None
    try:
        cmd = open(fifo, 'w')
        time.sleep(args.settle / 2)
        if scene == 'key': cmd.write('key\n'); cmd.flush()
        if scene == 'hidden': cmd.write('hide\n'); cmd.flush()
        if scene == 'covered':
            line = guard.stdout.readline().split()
            if line[:1] != ['window']: raise RuntimeError(f'no window to cover: {line}')
            cover = subprocess.Popen([str(tools['cover']), *line[2:6]])
        time.sleep(args.settle / 2)
        if p.poll() is not None:
            raise RuntimeError(f'{label} exited ({p.returncode}); guard: {guard.stdout.read() if guard.poll() is not None else ""}')
        cmd.write('mark\n'); cmd.flush()
        pids = family(p.pid, before)
        locked = screen_locked()
        m = measure(lambda: pids, args.seconds)
        if locked or screen_locked(): m['locked'] = True
        if p.poll() is None: cmd.write('mark\n'); cmd.flush()
        time.sleep(.3)
        log = work / 'qperf.log'
        marks = [float(l.split(' t=')[1]) for l in log.read_text(errors='replace').splitlines() if l.startswith('qperf cmd mark ')]
        if FRAMES and label.startswith('quiet') and len(marks) >= 2:
            m['frames'] = round(frames_in(log, marks[-2], marks[-1]) / args.seconds, 2)
        if p.poll() is not None:
            raise RuntimeError(f'{label} exited during {scene} ({p.returncode}); guard: {guard.stdout.read() if guard.poll() is not None else ""}')
        row = dict(app=label, scene=scene, seconds=args.seconds, **m, **({'tag': args.tag} if args.tag else {}))
        print(json.dumps(row), flush=True)
        with (args.out / 'runs.jsonl').open('a') as f:
            f.write(json.dumps(row) + '\n')
        return row
    finally:
        if cover: cover.kill()
        if p.poll() is None:
            p.terminate()
            try: p.wait(timeout=10)
            except subprocess.TimeoutExpired: p.kill(); p.wait()
        guard.kill()
        if not args.keep: shutil.rmtree(work, ignore_errors=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--out', type=Path, required=True)
    ap.add_argument('--doc', type=Path, required=True)
    ap.add_argument('--app', action='append', required=True, help='label=path.app; labels starting with "quiet" get a test library')
    ap.add_argument('--scenes', nargs='+', choices=SCENES, default=['front', 'key', 'covered', 'hidden'])
    ap.add_argument('--seconds', type=int, default=60)
    ap.add_argument('--settle', type=int, default=20)
    ap.add_argument('--runs', type=int, default=1)
    ap.add_argument('--keep', action='store_true')
    ap.add_argument('--env', action='append', default=[], help='K=V for every app (experiments)')
    ap.add_argument('--tag', default='', help='added to each row')
    ap.add_argument('--frames', action='store_true', help="count Quiet's frames (adds work to each)")
    args = ap.parse_args()
    if sys.platform != 'darwin': ap.error('macOS only')
    args.out.mkdir(parents=True, exist_ok=True)
    ENV.extend(args.env)
    if args.frames: FRAMES.append(1)
    args.doc = args.doc.resolve(strict=True)
    tools = dict(dylib=tool(args.out, 'qperf.dylib', LAUNCH / 'qperf.m', ['-dynamiclib', '-fobjc-arc', '-framework', 'Cocoa', '-framework', 'Metal', '-framework', 'QuartzCore', '-framework', 'IOSurface']),
                 winguard=tool(args.out, 'winguard', LAUNCH / 'winguard.m', ['-fobjc-arc', '-framework', 'Cocoa']),
                 cover=tool(args.out, 'cover', HERE / 'cover.m', ['-fobjc-arc', '-framework', 'Cocoa']))
    apps = [(a.split('=', 1)[0], Path(a.split('=', 1)[1]).resolve(strict=True)) for a in args.app]
    for _ in range(args.runs):
        for scene in args.scenes:
            for label, app in apps:
                if scene == 'sidebar' and not label.startswith('quiet'): continue
                one(args, label, app, scene, tools)


if __name__ == '__main__':
    main()
