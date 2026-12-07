"""Verify task history results against fixed synthetic SQLite databases and an exact Windows Worker."""

import argparse
from contextlib import closing
from hashlib import sha256
import json
from pathlib import Path
import sqlite3
import struct
import subprocess
from tempfile import TemporaryDirectory


PLUGIN = "com.zicode.devtools.task-history"
CAPABILITY = "devtools.task-history.inspect"
PROFILE = "resource.wasi.input.draft2"
CONTRACT = "1.0.0-rc.1"
MIME = "application/x-zicode-sqlite"
MAX_INPUT = 128 * 1024
MAX_RESULT = 2048
TITLE = "ZiDevTools 任务历史检查"
SCOPE = "确认共享一份静态任务历史 SQLite v1，查看完成、失败、取消数量和耗时。"
LABEL = "synthetic-private-label-未公开"
SCHEMA = """
CREATE TABLE task_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_key TEXT NOT NULL CHECK(length(task_key) BETWEEN 1 AND 96),
    title TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 128),
    phase TEXT NOT NULL CHECK(phase IN ('done', 'failed', 'cancelled')),
    elapsed_ms INTEGER NOT NULL CHECK(elapsed_ms >= 0),
    completed_at INTEGER NOT NULL
);
"""


def digest(raw):
    return sha256(raw).hexdigest()


def compact(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), sort_keys=True).encode()


def create_sqlite(path, records, *, version=1, schema=SCHEMA, padding=0):
    with closing(sqlite3.connect(path)) as db:
        db.execute(f"PRAGMA user_version={version}")
        db.executescript(schema)
        db.execute("PRAGMA ignore_check_constraints=ON")
        db.executemany(
            "INSERT INTO task_history(task_key, title, phase, elapsed_ms, completed_at) VALUES(?,?,?,?,?)",
            (("synthetic-tool", LABEL, phase, elapsed, 1_700_000_000) for phase, elapsed in records),
        )
        if padding:
            db.executescript("CREATE TABLE synthetic_padding(data BLOB);")
            db.execute("INSERT INTO synthetic_padding VALUES (zeroblob(?))", [padding])
        db.commit()
    return path.read_bytes()


def vectors(root):
    def fixture(name, records=(), **options):
        return create_sqlite(root / (name + ".sqlite3"), records, **options)

    mixed = fixture("mixed", [("done", 17), ("failed", 40), ("cancelled", 22)])
    yield "mixed", mixed, (1, 1, 1, "79", "40"), MIME, {}
    yield "empty", fixture("empty"), (0, 0, 0, "0", "0"), "application/octet-stream", {}
    yield "retention-limit", fixture("retention", [("done", 8)] * 1000), (1000, 0, 0, "8000", "8"), MIME, {}
    yield "retention-exceeded", fixture("over", [("done", 8)] * 1001), "HISTORY_LIMIT", MIME, {}
    max_int = 2**63 - 1
    yield "exact-total", fixture("exact", [("done", max_int), ("failed", max_int)]), (
        1, 1, 0, "18446744073709551614", "9223372036854775807"
    ), MIME, {}
    yield "bad-phase", fixture("phase", [("running", 12)]), "INVALID_HISTORY_ROW", MIME, {}
    yield "negative-time", fixture("negative", [("failed", -1)]), "INVALID_HISTORY_ROW", MIME, {}
    bad_schema = fixture("schema", schema=SCHEMA.replace("elapsed_ms INTEGER", "elapsed_ms TEXT"))
    yield "wrong-schema", bad_schema, "INVALID_HISTORY", MIME, {}
    yield "wrong-version", fixture("old", version=2), "INVALID_HISTORY", MIME, {}
    yield "wal", mixed[:18] + b"\x02\x02" + mixed[20:], "WAL_SNAPSHOT", MIME, {}
    yield "bad-format", b"not a synthetic database", "INVALID_DATABASE", MIME, {}
    large = fixture("large", padding=MAX_INPUT)
    assert len(large) > MAX_INPUT
    yield "file-limit", large, "INPUT_TOO_LARGE", MIME, {}
    yield "foreign-identity", mixed, "INVALID_REQUEST", MIME, {"capabilityId": "unrelated.preview"}
    yield "unexpected-input", mixed, "INVALID_REQUEST", MIME, {"input": {"showTitles": True}}


def request(raw, module, mime, changes):
    material = dict(
        resourceId="73646b15-11e5-4ab2-b707-6b91eeba8064",
        byteLength=len(raw), mimeType=mime, contentVersion=digest(raw),
    )
    invoke = dict(pluginId=PLUGIN, capabilityId=CAPABILITY, sceneId="programming", input={})
    invoke.update(changes)
    header = compact(dict(
        profile=PROFILE,
        request=dict(workerKind="wasi", workerPath="", **invoke),
        module=dict(byteLength=len(module), sha256=digest(module)),
        resources=[material],
    ))
    native = compact(dict(
        commandId=None, resourceInputProfile=PROFILE, resources=[dict(index=0, **material)], **invoke,
    ))
    return native, b"ZIRW\0\0\0\x02" + struct.pack("<I", len(header)) + header + module + raw


def check(result, expected):
    assert result["contractVersion"] == CONTRACT, result
    assert LABEL.encode() not in compact(result), result
    if isinstance(expected, str):
        assert not result["ok"] and result["data"] is None, result
        assert result["error"]["code"] == expected, result
    else:
        done, failed, cancelled, total, longest = expected
        assert result["ok"] and result["error"] is None, result
        data = result["data"]
        assert data["schemaVersion"] == 1 and data["recordCount"] == done + failed + cancelled, result
        assert (data["done"], data["failed"], data["cancelled"],
                data["totalElapsedMs"], data["longestElapsedMs"]) == expected, result
        assert f"累计耗时 {total} ms · 单次最长 {longest} ms" in data["text"], result


def invoke(args, input_bytes):
    out = subprocess.run(
        args, input=input_bytes, capture_output=True, timeout=20,
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    assert out.returncode == 0, (out.returncode, out.stderr.decode(errors="replace"), out.stdout[:500])
    return out.stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--worker-sha256", required=True)
    parser.add_argument("--module", type=Path, required=True)
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--native", type=Path)
    args = parser.parse_args()
    worker_hash = digest(args.worker.read_bytes())
    assert worker_hash == args.worker_sha256.lower(), worker_hash
    module = args.module.read_bytes()
    cases = []
    with TemporaryDirectory(dir=args.report.parent) as scratch:
        root = Path(scratch)
        for name, raw, expected, mime, changes in vectors(root):
            native_request, worker_request = request(raw, module, mime, changes)
            stdout = invoke([args.worker, "--zicode-plugin-worker"], worker_request)
            packet = json.loads(stdout)
            assert set(packet) == {"ok", "result", "error"}, (name, packet)
            assert packet["ok"] and packet["error"] is None, (name, packet)
            result = packet["result"]
            check(result, expected)
            assert len(compact(result)) <= MAX_RESULT, name
            if args.native:
                source = root / "native-snapshot.sqlite3"
                source.write_bytes(raw)
                assert json.loads(invoke([args.native, source], native_request)) == result, name
                assert source.read_bytes() == raw, name
            cases.append(dict(case=name, inputBytes=len(raw), inputSha256=digest(raw), result=result))
            print("passed", name, flush=True)
    report = dict(
        workerSha256=worker_hash, wasmSha256=digest(module), moduleBytes=len(module),
        workerProfile=PROFILE, cases=cases, nativeParity=args.native is not None,
    )
    args.report.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf8")


if __name__ == "__main__":
    main()
