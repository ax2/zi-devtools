"""Compare file search against the native adapter and Windows Studio Worker."""

import argparse
import json
from pathlib import Path
import struct
from tempfile import TemporaryDirectory

from verify_flow_recipe_plugin import compact, digest, invoke

PLUGIN = "com.zicode.devtools.file-search"
CAPABILITY = "devtools.files.text.search"
PROFILE = "resource.wasi.input.draft2"
CONTRACT = "1.0.0-rc.1"
TEXT = "text/plain"
MAX_INPUT = 128 * 1024
MAX_RESULT = 48 * 1024


def preview(total=0, lines=()):
    truncated = len(lines) < total
    prefix = "至少 " if truncated else ""
    return dict(text=f"命中 {prefix}{total} 行，显示 {len(lines)} 行。\n" + "".join(line + "\n" for line in lines),
                matchedLinesLowerBound=total, shownLines=len(lines), truncated=truncated)


def fixtures():
    yield "cjk-crlf-bom-and-selection-order", ["\ufeff无关\r\n搜索：中文\r\n".encode(), "中文\n中文\n".encode()], "中文", preview(3, (
        "文件 1 · 第 2 行  搜索：中文", "文件 2 · 第 1 行  中文", "文件 2 · 第 2 行  中文",
    ))
    yield "one-newline-per-match", [b"test test\ntest\nTEST\n"], "test", preview(2, (
        "文件 1 · 第 1 行  test test", "文件 1 · 第 2 行  test",
    ))
    yield "literal-and-no-matches", [b"this is not a regex"], ".*", preview()
    yield "empty-file-and-query-with-spaces", [b"", b" leading "], " leading ", preview(1, ("文件 2 · 第 1 行   leading ",))
    yield "invalid-utf8-in-second-file", [b"visible", b"\xff"], "visible", "INVALID_UTF8"
    yield "invalid-binary-nul", [b"visible\0"], "visible", "CONTAINS_NUL"
    yield "one-line-query", [b"test"], "test\r\n", "INVALID_QUERY"
    yield "query-utf8-byte-limit", [b"test"], "中" * 43, "INVALID_QUERY"
    yield "empty-query", [b"test"], "  ", "INVALID_QUERY"
    yield "exact-size-across-snapshot-windows", [b"x" * MAX_INPUT, b""], "y", preview()
    yield "exact-size-two-files", [b"x" * (MAX_INPUT // 2), b"y" * (MAX_INPUT // 2)], "z", preview()
    yield "total-limit-before-reading", [b"x" * MAX_INPUT, b"y"], "x", "INPUT_TOO_LARGE"
    yield "dense-matches-stop-at-preview-cap", [b"x\n" * (MAX_INPUT // 2)], "x", preview(33, tuple(
        f"文件 1 · 第 {line} 行  x" for line in range(1, 33)
    ))
    yield "sparse-match-after-65535-lines", [b"x\n" * (MAX_INPUT // 2 - 1) + b"z\n"], "z", preview(1, ("文件 1 · 第 65536 行  z",))
    yield "hidden-invalid-utf8-after-dense-matches", [b"x\n" * 64, b"\xff"], "x", "INVALID_UTF8"
    long_line = "星" * 100 + "🧪" + "你" * 100
    excerpt = "…" + "星" * 10 + "🧪" + "你" * 52 + "…"
    yield "utf8-excerpt-keeps-hit", [long_line.encode()], "🧪", preview(1, (f"文件 1 · 第 1 行  {excerpt}",))
    line = "x" + "\x01" * 191
    yield "largest-escaped-preview", [(line + "\n").encode() * 32], "x", preview(32, tuple(
        f"文件 1 · 第 {i} 行  {line}" for i in range(1, 33)
    ))


def wire(module, sources, query):
    resources = [dict(resourceId=f"{index:08}-1212-4212-8212-121212121212", byteLength=len(source),
                      mimeType=TEXT, contentVersion=digest(source)) for index, source in enumerate(sources, 1)]
    common = dict(pluginId=PLUGIN, capabilityId=CAPABILITY, sceneId="programming", input=dict(query=query))
    direct = compact(dict(**common, commandId=None, resourceInputProfile=PROFILE,
                          resources=[dict(index=index, **item) for index, item in enumerate(resources)]))
    header = compact(dict(profile=PROFILE, request=dict(workerKind="wasi", workerPath="", **common),
                          module=dict(byteLength=len(module), sha256=digest(module)), resources=resources))
    return direct, b"ZIRW\0\0\0\x02" + struct.pack("<I", len(header)) + header + module + b"".join(sources)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("native", "module", "worker", "evidence"):
        parser.add_argument("--" + option, type=Path, required=True)
    args = parser.parse_args()
    module = args.module.read_bytes()
    rows, failures = [], []
    with TemporaryDirectory() as folder:
        for name, sources, query, expected in fixtures():
            local = [Path(folder) / f"fixture-{i}.txt" for i in range(len(sources))]
            for file, source in zip(local, sources, strict=True):
                file.write_bytes(source)
            request, worker_input = wire(module, sources, query)
            try:
                native = invoke([args.native, *local], request)
                response = invoke([args.worker, "--zicode-plugin-worker"], worker_input)
                assert response["ok"], response
                result = response["result"]
                assert len(compact(result)) <= MAX_RESULT
                assert result == native, (result, native)
                if isinstance(expected, str):
                    assert result == dict(contractVersion=CONTRACT, ok=False, data=None,
                                          error=dict(code=expected, message=result["error"]["message"]))
                else:
                    assert result == dict(contractVersion=CONTRACT, ok=True, data=expected, error=None)
                assert [file.read_bytes() for file in local] == sources
            except Exception as failure:
                failures.append(dict(case=name, error=str(failure)[:700]))
                print(f"FAIL {name} {str(failure)[:250]}", flush=True)
            else:
                rows.append(dict(case=name, sources=[dict(byteLength=len(item), sha256=digest(item)) for item in sources],
                                 outputSha256=digest(compact(result)), ok=result["ok"]))
                print(f"PASS {name}", flush=True)
        request, worker_input = wire(module, [b"x"], "x")
        changed = Path(folder) / "changed.txt"
        changed.write_bytes(b"y")
        native = invoke([args.native, changed], request)
        try:
            invoke([args.worker, "--zicode-plugin-worker"], worker_input[:-1] + b"y")
        except RuntimeError as failure:
            worker_rejected = "Resource Worker content mismatch" in str(failure)
        else:
            worker_rejected = False
        rejected_corrupt_snapshot = (
            worker_rejected and native["ok"] is False and native["error"]["code"] == "INVALID_RESOURCE"
        )
        if rejected_corrupt_snapshot:
            print("PASS corrupt-snapshot-rejected-before-wasm", flush=True)
        else:
            failures.append(dict(case="corrupt-snapshot-rejected-before-wasm", error="unexpected digest handling"))
    proof = dict(passed=len(rows), wasmSha256=digest(module), workerSha256=digest(args.worker.read_bytes()),
                 workerProfile=PROFILE, rejectedCorruptSnapshot=rejected_corrupt_snapshot, cases=rows, failures=failures)
    args.evidence.write_text(json.dumps(proof, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    raise SystemExit(bool(failures))


if __name__ == "__main__":
    main()
