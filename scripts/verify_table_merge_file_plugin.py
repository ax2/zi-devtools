"""Verify ordered resources and exact exports using the Windows Studio Worker."""
import argparse
import csv
import hashlib
import io
import json
from pathlib import Path
import struct
import subprocess
from time import perf_counter

from table_merge_file_manifest import FILE_BYTES, INPUT, OUTPUT, PLUGIN, PREFIX, PROFILE, RESULT_BYTES, dump

CSV = "text/csv"
JSON = "application/json"
TSV = "text/tab-separated-values"
WORKER_REJECTIONS = {"file-size-cap-plus-one":"resource_input_too_large",
                     "must-confirm-two-snapshots":"resource_profile_unsupported",
                     "dense-rows-compute-budget":"WASI fuel exhausted"}


def compact(data):
    return json.dumps(data, ensure_ascii=False, separators=(",", ":")).encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def csv_table(heading, rows, delimiter=","):
    stream = io.StringIO(newline="")
    writer = csv.writer(stream, lineterminator="\n", delimiter=delimiter)
    writer.writerow(heading)
    writer.writerows(rows)
    return stream.getvalue().encode()


def csv_cells(rows):
    return [[compact(value).decode() if not isinstance(value, str) and value is not None else value
             for value in row] for row in rows]


def fixtures():
    payload = "表格取样" * 20
    headings = ["id", "value"]
    left = [[f"key-{i}", payload + f"-left-{i}"] for i in range(192)]
    right = [[f"key-{i}", [-(2**63), 2**64 - 1][i % 2], payload] for i in range(128, 320)]
    right[1][0] = right[0][0]  # Retain ordered duplicate matches.
    sources = [(CSV, csv_table(headings, left)), (JSON, compact({"headers": ["id","value","note"], "rows": right}))]
    assert all(32768 < len(blob) <= FILE_BYTES for _, blob in sources)
    columns = ["id", "value", "id_right1", "value_right1", "note"]
    joined = [(entry, [item for item in right if item[0] == entry[0]]) for entry in left]
    inner = [entry + item for entry, matches in joined for item in matches]
    outer = [entry + item for entry, matches in joined for item in (matches or [[None] * 3])]
    options = {"leftFormat":"csv","rightFormat":"json","leftKey":"id","rightKey":"id"}
    yield "large-left-duplicates", "left", options, sources, (columns, outer)
    yield "large-inner-duplicates", "inner", options, sources, (columns, inner)
    yield "large-columns-mixed", "columns", options, sources, (columns, [a + b for a, b in zip(left, right, strict=True)])
    append_right = [[f"tsv-{i}", payload + f"-right-{i}"] for i in range(192)]
    yield "large-append-mixed", "append", {"leftFormat":"csv","rightFormat":"tsv"}, [
        sources[0], (TSV, csv_table(headings[::-1], [row[::-1] for row in append_right], "\t"))
    ], (headings, left + append_right)
    exact = "界" * ((FILE_BYTES - len(b"id,value\nfull,\n")) // 3)
    pad = FILE_BYTES - len(csv_table(headings, [["full", exact]]))
    exact += "x" * pad
    exact_left = csv_table(headings, [["full", exact]])
    exact_right = csv_table(headings, [["full", exact]], "\t")
    assert len(exact_left) == len(exact_right) == FILE_BYTES
    yield "both-inputs-at-byte-cap", "append", {"leftFormat":"csv","rightFormat":"tsv"}, [
        (CSV, exact_left), (TSV, exact_right)
    ], (headings, [["full", exact],["full", exact]])
    yield "file-size-cap-plus-one", "left", options, [(CSV, exact_left + b"x"), sources[1]], "INPUT_TOO_LARGE"
    yield "invalid-right-utf8", "inner", options, [sources[0], (JSON, b"\xff")], "INVALID_RIGHT_TABLE"
    yield "must-confirm-two-snapshots", "inner", options, sources[:1], "INVALID_RESOURCE"
    yield "missing-exact-key", "inner", {**options,"rightKey":"missing"}, sources, "INVALID_JOIN_KEY"
    yield "mixed-empty-join-keeps-columns", "inner", options, [
        (CSV, b"id,value\nleft,2\n"), (JSON, compact({"headers": ["id","value","note"], "rows": [["right",3,True]]}))
    ], (columns, [])
    expanded = [(CSV, csv_table(headings, [["same", payload]] * 64))] * 2
    yield "too-many-expanded-result-bytes", "left", {"leftFormat":"csv","rightFormat":"csv"}, expanded, "TABLE_MERGE_FAILED"



    for count in (2500, 5000):
        small = "stable-label" if count == 2500 else "x"
        left = [[f"l{i:04}", small] for i in range(count)]
        right = [[f"l{i:04}" if count == 2500 else f"r{i:04}", str(i)] for i in range(count)]
        ordered = [(CSV, csv_table(headings, table)) for table in (left, right)]
        rows = [a + b for a, b in zip(left, right, strict=True)] if count == 2500 else [
            a + [None, None] for a in left
        ]
        yield f"many-rows-{count}-both-files", "left", {"leftFormat":"csv","rightFormat":"csv"}, ordered, (
            ["id","value","id_right1","value_right1"], rows
        )
    rows = [[f"l{i:04}", "x"] for i in range(7000)]
    left = csv_table(headings, rows)
    right = csv_table(headings, [(row[0], "z") for row in rows])
    assert len(left) == len(right) == 56009
    yield "dense-rows-compute-budget", "left", {"leftFormat":"csv","rightFormat":"csv"}, [
        (CSV,left), (CSV,right)
    ], "WASI fuel exhausted"

def worker_frame(module, mode, options, sources):
    request = {"workerKind":"wasi", "workerPath":"", "pluginId":PLUGIN, "sceneId":"fixture",
               "capabilityId":PREFIX + mode, "commandId":None, "input":options,
               "resourceOutputProfile":OUTPUT, "executionProfile":PROFILE}
    resources = [
        {"resourceId":f"aaaaaaaa-aaaa-4aaa-8aaa-{index:012d}", "contentVersion":digest(blob), "mimeType":mime, "byteLength":len(blob)}
        for index, (mime, blob) in enumerate(sources)
    ]
    header = compact({"profile":INPUT, "request":request, "resources":resources,
                      "module":{"byteLength":len(module),"sha256":digest(module)}})
    return b"ZIRW\0\0\0\x02" + struct.pack("<I", len(header)) + header + module + b"".join(
        blob for _, blob in sources
    )


def replay(worker, module, mode, options, sources, worker_error=None):
    start = perf_counter()
    run = subprocess.run([worker, "--zicode-plugin-worker"], input=worker_frame(module, mode, options, sources),
                         capture_output=True, timeout=15, creationflags=subprocess.CREATE_NO_WINDOW)
    elapsed = round(1000 * (perf_counter() - start), 1)
    if worker_error is not None:
        assert run.returncode == 1 and json.loads(run.stdout) == {"ok":False,"result":None,"error":worker_error}
        return {"ok":False,"data":None,"error":{"code":worker_error}}, [], elapsed
    assert run.returncode == 0 and run.stdout.startswith(b"ZIWO\0\0\0\x01"), (run.stdout[:300], run.stderr[:500])
    end = 12 + struct.unpack_from("<I", run.stdout, 8)[0]
    decoded = json.loads(run.stdout[12:end])
    outputs = []
    for index, descriptor in enumerate(decoded["resources"]):
        length = descriptor["byteLength"]
        content = run.stdout[end:end + length]
        end += length
        assert descriptor["index"] == index and len(content) == length and digest(content) == descriptor["contentVersion"]
        outputs.append((descriptor["mimeType"], content))
    assert end == len(run.stdout), "Output frame has trailing bytes"
    return decoded["result"], outputs, elapsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--module", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    if args.evidence.exists():
        parser.error("evidence path must be new")
    module = args.module.read_bytes()
    cases = []
    for name, mode, options, sources, expected in fixtures():
        worker_error = WORKER_REJECTIONS.get(name)
        result, outputs, elapsed = replay(args.worker, module, mode, options, sources, worker_error)
        if isinstance(expected, str):
            assert result["ok"] is False and result["data"] is None and result["error"]["code"] == (worker_error or expected) and not outputs, name
        else:
            headings, rows = expected
            assert result["ok"] is True and result["error"] is None, (name, result)
            meta = result["data"]
            assert meta["text"] and len(compact(result)) <= 8192 and meta["sourceByteCounts"] == [len(blob) for _, blob in sources]
            assert [mime for mime, _ in outputs] == [CSV, JSON]
            assert outputs[0][1] == csv_table(headings, csv_cells(rows)), (name, "CSV bytes differ")
            assert outputs[1][1] == compact({"headers":headings, "rows":rows}), (name, "columnar JSON differs")
            assert meta["outputRows"] == len(rows) and meta["outputColumns"] == len(headings)
            assert [meta["csvBytes"], meta["jsonBytes"]] == [len(data) for _, data in outputs]
            assert all(len(raw) <= RESULT_BYTES for _, raw in outputs)
        cases.append({"case":name, "mode":mode, "options":options, "elapsedMs":elapsed,
                      "inputs":[{"mime":mime,"bytes":len(raw),"sha256":digest(raw)} for mime, raw in sources],
                      "outputs":[{"mime":mime,"bytes":len(raw),"sha256":digest(raw)} for mime, raw in outputs],
                      "error":result["error"], "failureStage":"worker" if worker_error else "guest" if not result["ok"] else None})
        print(f"{name}: pass ({elapsed} ms)")
    dump(args.evidence, {"plugin":PLUGIN, "inputProfile":INPUT, "outputProfile":OUTPUT, "executionProfile":PROFILE,
                         "workerSha256":digest(args.worker.read_bytes()), "wasmBytes":len(module),
                         "wasmSha256":digest(module), "cases":cases})


if __name__ == "__main__":
    main()