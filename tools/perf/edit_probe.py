"""Measure CPU and peak physical footprint during the million-character frame benchmark on macOS.

python3 tools/perf/gen_library.py /tmp/quiet-edit-source
python3 tools/perf/edit_probe.py target/release/quiet_md /tmp/quiet-edit-source
The binary must be built with --release --features devtools. Only a temporary copy is edited.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from threading import Event, Thread

from idle_probe import Usage


def main():
    if sys.platform != 'darwin' or len(sys.argv) != 3:
        sys.exit(__doc__)
    binary = Path(sys.argv[1]).resolve(strict=True)
    if b'devtools: cannot read' not in binary.read_bytes():
        sys.exit('Build the binary with --features devtools.')
    meter = Usage()
    with tempfile.TemporaryDirectory(prefix='quiet-edit-') as work:
        root = Path(work)
        library = root / 'library'
        shutil.copytree(sys.argv[2], library)
        script = root / 'steps'
        script.write_text('''resize 1280 800
wait 900
row 产品知识库 · 合订本（100 万字）
wait 800
showing 产品知识库 · 合订本（100 万字）
click 700 248
key end
wait 300
frame
bench 100 type x
bench 100 key backspace
bench 100 wheel 900 500 40
wait 400
quit
''')
        env = dict(os.environ, QUIET_MD_HOME=str(library), FDL_SCRIPT=str(script), QUIET_NO_TELEMETRY='1')
        env.pop('QUIET_MD_FOLDERS', None)
        proc = subprocess.Popen([binary], env=env, cwd=root, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        samples = []
        stop = Event()
        def collect():
            while not stop.wait(.02):
                try:
                    samples.append(meter.read(proc.pid))
                except RuntimeError:
                    return
        sampler = Thread(target=collect)
        sampler.start()
        start = None
        phases = 0
        try:
            for line in proc.stdout:
                if line.startswith('devtools: frame '):
                    start = meter.read(proc.pid)
                elif start and line.startswith('bench "'):
                    end = meter.read(proc.pid)
                    cpu = end[1] - start[1]
                    peak = max([end[2]] + [v[2] for v in samples if start[0] <= v[0] <= end[0]])
                    print(json.dumps(dict(benchmark=line.strip(), cpu=round(100*cpu/(end[0]-start[0]), 1),
                                          cpu_ms_per_operation=round(1000*cpu/100, 2), peak_mib=round(peak, 1))))
                    start = end
                    phases += 1
                else:
                    print(line.rstrip(), file=sys.stderr)
            if proc.wait() or phases != 3:
                sys.exit('The benchmark did not finish all three phases.')
        finally:
            stop.set()
            sampler.join()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=10)


if __name__ == '__main__':
    main()
