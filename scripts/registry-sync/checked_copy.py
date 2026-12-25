"""Verify every registry copy before the caller can advance its watermark."""

import json
from pathlib import Path
import re
import tempfile
import time

_DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
_TRANSIENT = re.compile(
    r"\b(?:429|5\d\d)\b|timeout|timed out|connection (?:reset|refused)|"
    r"temporar(?:y|ily) unavailable|unexpected EOF|too many requests",
    re.IGNORECASE,
)


def inventory(lines):
    """Parse the four-column Quay export. A truncated row is not a deletion."""
    result = {}
    for line in lines:
        if not line.strip():
            continue
        columns = line.split("|")
        if len(columns) != 4:
            raise ValueError("incomplete Quay inventory row")
        name, tag, digest, _ = columns
        if name.endswith("-build-cache"):
            continue
        key = (name, tag)
        if not name or not tag or not _DIGEST.fullmatch(digest):
            raise ValueError("missing image, tag or SHA-256 digest")
        if key in result and result[key] != digest:
            raise ValueError("inconsistent Quay inventory")
        result[key] = digest
    return result


def _receipts(report, expected):
    records = {}
    with report.open(encoding="utf-8") as stream:
        for line in stream:
            record = json.loads(line)
            key = (record["name"], record["tag"])
            if key in records or key not in expected or record["expected"] != expected[key]:
                raise ValueError("unexpected, duplicate or stale copy receipt")
            if type(record["ok"]) is not bool:
                raise ValueError("invalid worker status")
            records[key] = record
    if records.keys() != expected.keys():
        raise ValueError("incomplete worker report")
    return records


def copy_checked(todo, plan_dir, report_dir, run_worker, read_back, *,
                 workers=1, attempts=3, sleep=time.sleep):
    """Return (verified, outstanding). Protocol failures abort the whole run.

    run_worker(plan_path, concurrency) must return the exit code of a synchronous
    worker. read_back(name, tag) queries the destination using fresh credentials.
    Use a new plan for each attempt because the worker resumes by basename.
    """
    pending = {(name, tag): digest for name, tag, digest in todo}
    if len(todo) != len(pending) or any(
        not n or not t or not _DIGEST.fullmatch(d) for (n, t), d in pending.items()
    ):
        raise ValueError("invalid or duplicate copy target")
    ok = 0
    for attempt in range(attempts):
        if not pending:
            break
        if attempt:
            sleep(5 * 2 ** (attempt - 1))
        with tempfile.NamedTemporaryFile(
            mode="w", encoding="utf-8", prefix="qsync-", suffix=".json",
            dir=plan_dir, delete=False,
        ) as plan:
            json.dump([[n, t, d] for (n, t), d in pending.items()], plan)
        path = Path(plan.name)
        report = Path(report_dir) / f"copy-{path.stem}.jsonl"
        if report.exists():
            raise FileExistsError("worker report already exists")
        concurrency = 1 if attempt else max(1, min(int(workers), 2, len(pending)))
        if run_worker(path, concurrency) != 0:
            raise RuntimeError("copy worker exited unsuccessfully")
        retry = {}
        for (name, tag), record in _receipts(report, pending).items():
            digest = pending[name, tag]
            if record["ok"]:
                if record["digest"] != digest:
                    raise ValueError("worker reported success for the wrong digest")
                actual = read_back(name, tag)
                if actual == digest:
                    ok += 1
                # A failed read does not justify overwriting a potentially newer tag.
            elif _TRANSIENT.search(record.get("err") or ""):
                retry[name, tag] = digest
        pending = retry
    return ok, len(todo) - ok
