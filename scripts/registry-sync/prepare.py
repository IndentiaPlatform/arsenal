"""Prepare a checked variant of the existing Quay timer, offline by default.

Run on the timer host. Nothing from either operator-owned file is printed.
The original copier and all its other consumers are left alone.
"""

import argparse
import os
from pathlib import Path
import tempfile
import time


def replace_once(source, old, new):
    if source.count(old) != 1:
        raise ValueError("unrecognised timer or copier version")
    return source.replace(old, new)


def transform(timer, worker):
    """Keep local paths, login and subprocess configuration on the operator's host."""
    worker = replace_once(worker, 'f"docker://{src}/{name}:{tag}"',
                          'f"docker://{src}/{name}@{expected}"')
    worker = replace_once(worker, "blobs(item[0], item[1])", "blobs(item[0], item[2])")
    worker = replace_once(worker, 'm = raw(f"{name}:{tag}")', 'm = raw(f"{name}@{tag}")')
    worker = replace_once(worker, 'digest == expected or not (expected or "").startswith("sha256:")',
                          'digest == expected')
    rows = timer.index("    rows = [line.split(")
    end = timer.index("\n", timer.index('endswith("-build-cache")', rows))
    timer = timer[:rows] + "    return inventory(p.stdout.splitlines())" + timer[end:]
    timer = replace_once(timer, "def quay_tags(since_ms):",
                         "from checked_copy import copy_checked, inventory\n\n\ndef quay_tags(since_ms):")
    timer = replace_once(timer, "cf.ThreadPoolExecutor(6)", "cf.ThreadPoolExecutor(2)")
    start = timer.index("    ok = fail = 0\n    if todo:")
    end = timer.index("    if fail == 0:", start)
    block = timer[timer.index("        with open(", start):timer.index("        log =", start)]
    block = replace_once(block, 'f"{DIR}/qsync-{stamp}.out"', 'lst.with_suffix(".out")')
    block = replace_once(block, 'subprocess.run(["python3", "/root/copy_images6.py"',
                         'return subprocess.run(["python3", checked_worker')
    block = replace_once(block, 'os.environ.get("QSYNC_WORKERS", "3")', 'str(workers)')
    block = replace_once(block, "timeout=3 * 3600)", "timeout=3 * 3600).returncode")
    reports = timer.split('log = f"', 1)[1].split('/copy-qsync-{stamp}.jsonl"', 1)[0]
    if not reports.startswith("/") or "\n" in reports:
        raise ValueError("unrecognised report directory")
    timer = timer[:start] + f'''    checked_worker = os.path.join(os.path.dirname(os.path.abspath(__file__)), "qsync_worker.py")
    def run_worker(lst, workers):
{block}    def read_back(name, tag):
        nonlocal auth, refresh
        if time.monotonic() >= refresh:
            auth = arsenal_auth()
            refresh = time.monotonic() + 300
        return arsenal_digest(auth, name, tag)

    refresh = 0
    ok, fail = copy_checked(todo, DIR, {reports!r}, run_worker, read_back,
                            workers=os.environ.get("QSYNC_WORKERS", "1"))
''' + timer[end:]
    compile(timer, "qsync.py", "exec")
    compile(worker, "qsync_worker.py", "exec")
    return timer, worker


def atomic_write(target, data):
    with tempfile.NamedTemporaryFile(mode="w", dir=target.parent, delete=False) as out:
        out.write(data)
        out.flush()
        os.fsync(out.fileno())
    try:
        os.chmod(out.name, target.stat().st_mode & 0o700 if target.exists() else 0o600)
        os.replace(out.name, target)
    finally:
        Path(out.name).unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("timer", type=Path)
    parser.add_argument("worker", type=Path)
    parser.add_argument("--install", action="store_true")
    args = parser.parse_args()
    original = args.timer.read_text()
    timer, worker = transform(original, args.worker.read_text())
    helper = Path(__file__).with_name("checked_copy.py").read_text()
    compile(helper, "checked_copy.py", "exec")
    if args.install:
        for name, data in [("checked_copy.py", helper), ("qsync_worker.py", worker)]:
            target = args.timer.with_name(name)
            if target.exists() and target.read_text() != data:
                raise ValueError(f"{name} already exists with different content")
            if not target.exists():
                atomic_write(target, data)
        if args.timer.read_text() != original:
            raise RuntimeError("timer changed during preparation")
        backup = args.timer.with_suffix(f".py.backup-{time.time_ns()}")
        atomic_write(backup, original)
        atomic_write(args.timer, timer)
        print(f"Installed. Backup saved to {backup}")
    else:
        print("Timer and worker validated. No files changed.")


if __name__ == "__main__":
    main()
