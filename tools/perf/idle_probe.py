"""macOS process CPU, physical footprint, window launch and disk-change latency.

Example: python3 tools/perf/idle_probe.py target/release/quiet_md stress multi --warmup 60 --seconds 75
Each scene gets a fresh synthetic library. Output is JSON lines. CPU 100% is one core.
No script driver runs while measuring idle. Window visibility/activation is observed.
"""
import argparse
import ctypes
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
SCENES = ['short', 'large', 'long', 'board', 'table', 'photo', 'stress', 'multi', 'burst']
PARAGRAPH = 'A plain paragraph with some text.\n\n'


class Usage:
    def __init__(self):
        self.proc = ctypes.CDLL('/usr/lib/libproc.dylib')
        clock = ctypes.CDLL('/usr/lib/libSystem.B.dylib')
        scale = (ctypes.c_uint32 * 2)()
        clock.mach_timebase_info(ctypes.byref(scale))
        self.seconds_per_tick = scale[0] / scale[1] / 1e9

    def read(self, pid):
        # rusage_info_v2 starts with a 16-byte UUID, then uint64 counters.
        values = (ctypes.c_uint64 * 24)()
        if self.proc.proc_pid_rusage(pid, 2, ctypes.byref(values)):
            raise RuntimeError(f'Could not sample process {pid}')
        cpu_seconds = (values[2] + values[3]) * self.seconds_per_tick
        return time.monotonic(), cpu_seconds, values[9] / (1024 ** 2)


def fixture(work, scene):
    library = work / 'library'
    (library / '.quiet').mkdir(parents=True)
    (library / '.quiet/preferences.json').write_text(json.dumps({
        'seen_version': '0.2.0', 'start_folder': False, 'auto_update': False,
    }))
    if scene == 'board':
        shutil.copy(REPO / 'shared-mock/library/Boards/Plan a trip.excalidraw', library / 'board.excalidraw')
    elif scene == 'table':
        shutil.copy(REPO / 'shared-mock/library/Databases/Reading list.sqlite', library / 'table.sqlite')
    elif scene == 'photo':
        shutil.copy(REPO / 'shared-mock/guides/assets/sample-photo.jpg', library / 'photo.jpg')
        (library / 'A.md').write_text('![Photo](photo.jpg)\n')
    else:
        (library / 'A.md').write_text(PARAGRAPH * (3000 if scene == 'long' else 1))
    if scene in ('large', 'stress', 'multi', 'burst'):
        for i in range(2000 if scene == 'large' else 15000):
            group = library / f'group-{i // 50:02}'
            group.mkdir(exist_ok=True)
            (group / f'p{i}.md').write_text('Plain text.\n')
    paths = []
    if scene == 'multi':
        path = work / 'outside.md'
        path.write_text(PARAGRAPH)
        paths.append(str(path))
    return library, paths


def windows(helper, pid):
    count, active = subprocess.check_output([helper, str(pid)], text=True).split()
    return int(count), bool(int(active))


def measure(usage, pid, duration, tick):
    first = usage.read(pid)
    prev = first
    samples = []
    for second in range(duration):
        tick(second)
        time.sleep(1)
        now = usage.read(pid)
        samples.append([round(100 * (now[1]-prev[1]) / (now[0]-prev[0]), 3), round(now[2], 1)])
        prev = now
    return dict(cpu=round(100 * (prev[1]-first[1]) / (prev[0]-first[0]), 3),
                footprint_mib=round(statistics.mean(row[1] for row in samples), 1),
                peak_mib=max(row[1] for row in samples), samples_cpu_mib=samples)


def wait_for(check, timeout, description):
    start = time.monotonic()
    while not check():
        if time.monotonic() - start > timeout:
            raise RuntimeError(f'Timed out waiting for {description}')
        time.sleep(.05)
    return round(time.monotonic() - start, 3)


def run(args, scene, work, helper, usage):
    library, paths = fixture(work, scene)
    env = dict(os.environ, QUIET_MD_HOME=str(library), QUIET_NO_TELEMETRY='1')
    for key in ('QUIET_MD_FOLDERS', 'FDL_SCRIPT', 'FDL_FRAMES', 'FDL_NOBLINK', 'FDL_ANIMATE'):
        env.pop(key, None)
    start = time.monotonic()
    with (work / 'app.log').open('w') as log:
        p = subprocess.Popen([args.binary, '-ApplePersistenceIgnoreState', 'YES', *paths],
                             env=env, stdout=log, stderr=log)
        try:
            wait_for(lambda: p.poll() is None and windows(helper, p.pid)[0] > 0, 20, 'first window')
            launch = round(time.monotonic() - start, 3)
            time.sleep(args.warmup)
            def tick(i):
                if scene == 'burst' and i < 10:
                    (library / 'group-00' / f'new{i}.md').write_text('New note.\n')
            def report(state, duration, tick):
                before = windows(helper, p.pid)
                values = measure(usage, p.pid, duration, tick)
                after = windows(helper, p.pid)
                print(json.dumps(dict(scene=scene, state=state, window_seconds=launch,
                                      window_before=before, window_after=after, **values)), flush=True)
            expected = 2 if scene == 'multi' else 1
            if windows(helper, p.pid)[0] != expected:
                raise RuntimeError(f'Expected {expected} visible windows for {scene}')
            report('visible', args.seconds, tick)
            if scene == 'stress':
                # Measure when the app has indexed an external change, independently of rendering.
                index, = library.glob('.quiet/local/*/files.json')
                note = library / 'group-00' / 'external-probe.md'
                note.write_text('External writer.\n')
                def indexed(name):
                    return f'group-00/{name}'.encode() in index.read_bytes()
                added = wait_for(lambda: indexed(note.name), 15, 'external addition')
                moved = note.with_name('renamed-probe.md')
                note.rename(moved)
                renamed = wait_for(lambda: indexed(moved.name) and not indexed(note.name), 15, 'external rename')
                print(json.dumps(dict(scene=scene, added_seconds=added, renamed_seconds=renamed)), flush=True)
            if scene in ('short', 'large', 'stress', 'multi'):
                subprocess.run([helper, str(p.pid), 'hide'], check=True)
                wait_for(lambda: windows(helper, p.pid)[0] == 0, 5, 'hidden windows')
                time.sleep(3)
                report('hidden', args.hidden_seconds, lambda _: None)
        finally:
            if p.poll() is None:
                p.terminate()
                p.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('scenes', choices=SCENES, nargs='+')
    parser.add_argument('--warmup', type=int, default=60)
    parser.add_argument('--seconds', type=int, default=30)
    parser.add_argument('--hidden-seconds', type=int, default=15)
    args = parser.parse_args()
    if sys.platform != 'darwin' or min(args.seconds, args.hidden_seconds) < 1 or args.warmup < 0:
        parser.error('Requires macOS and positive sampling intervals')
    args.binary = args.binary.resolve(strict=True)
    usage = Usage()
    with tempfile.TemporaryDirectory(prefix='quiet-idle-') as temp:
        root = Path(temp)
        helper = root / 'windows'
        subprocess.run(['clang', '-fobjc-arc', '-framework', 'Cocoa', HERE / 'idle_window.m', '-o', helper], check=True)
        for i, scene in enumerate(args.scenes):
            run(args, scene, root / str(i), helper, usage)


if __name__ == '__main__':
    main()
