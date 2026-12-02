"""Compare the Obsidian snapshot inventory through native Rust and Windows Studio Worker."""

import argparse
import json
from pathlib import Path
import struct
from tempfile import TemporaryDirectory

from verify_flow_recipe_plugin import compact, digest, invoke

PLUGIN = "com.zicode.devtools.obsidian-links"
CAPABILITY = "devtools.obsidian.links.preview"
PROFILE = "resource.wasi.input.draft2"
CONTRACT = "1.0.0-rc.1"
MAX_INPUT = 32 * 1024
MAX_RESULT = 48 * 1024


def view(lines=(), *, more=False):
    suffix = "（还有更多）" if more else ""
    return dict(text=f"显示 {len(lines)} 条双链{suffix}。\n" + "".join(line + "\n" for line in lines),
                shownLinks=len(lines), truncated=more)


def fixtures():
    yield "cjk-bom-crlf-anchors-aliases", "\ufeff[[目录/计划#下周|别名]]\r\n![[图像.png]] [[#^current]]".encode(), view((
        "第 1 行 · 链接 · 目录/计划#下周 | 别名", "第 2 行 · 嵌入 · 图像.png", "第 2 行 · 链接 · #^current",
    ))
    yield "skip-markdown-code-metadata-and-comments", (
        "---\nvalue: '[[fake]]'\n---\n`[[inline]]` \\[[escaped]]\n\n~~~md\n[[fenced]]\n~~~\n\n    [[indented]]\n\n%% [[comment]] %% [[real]]\n"
    ).encode(), view(("第 12 行 · 链接 · real",))
    yield "leave-targets-inert", "[[../../folder/document]] ![[https://example.invalid/file]] [[C:\\test.md|仅文本]]".encode(), view((
        "第 1 行 · 链接 · ../../folder/document", "第 1 行 · 嵌入 · https://example.invalid/file", "第 1 行 · 链接 · C:\\test.md | 仅文本",
    ))
    yield "table-alias", "[[名称\\|表格别名]]".encode(), view(("第 1 行 · 链接 · 名称 | 表格别名",))
    yield "ignore-normal-link-destination-and-title", (
        b'[web](https://example.invalid/[[url-false]] "[[title-false]]") [[real]]'
    ), view(("第 1 行 · 链接 · real",))
    yield "ignore-reference-definition-and-retain-wiki-label", (
        b"[site]: https://example.invalid/[[definition-false]]\n"
        b"[site]: https://example.invalid/[[duplicate-definition-false]]%%\n\n[site] [[site]]"
    ), view(("第 4 行 · 链接 · site",))
    yield "ignore-standard-image-and-retain-wiki-embed", (
        b'![image](https://example.invalid/[[image-false]]) ![[real-asset]]'
    ), view(("第 1 行 · 嵌入 · real-asset",))
    yield "retain-closing-brackets-in-ordinary-link-label", (
        b'[outer [label]](https://example.invalid/[[nested-false]]) [[real]]'
    ), view(("第 1 行 · 链接 · real",))
    yield "ignore-standard-autolink", b'<https://example.invalid/[[autolink-false]]> [[real]]', view(("第 1 行 · 链接 · real",))
    yield "empty-file", b"", view()
    yield "ignore-malformed-empty-blocks", b"[ ] [[ ]] [[#]] [[unclosed \n [[# ]]", view()
    yield "reject-late-invalid-utf8", b"[[x]] " * 25 + b"\xff", "INVALID_UTF8"
    yield "reject-binary-nul", b"[[x]]\0", "CONTAINS_NUL"
    yield "exact-input-and-sparse-links", b"n" * (MAX_INPUT - 7) + b"\n[[x]]\n", view(("第 2 行 · 链接 · x",))
    yield "size-over-limit", b"n" * (MAX_INPUT + 1), "INPUT_TOO_LARGE"
    yield "truncated-dense-results", b"[[x]] " * (MAX_INPUT // 6), view(("第 1 行 · 链接 · x",) * 24, more=True)
    ignored = b"`[[ignore]]`\n"
    yield "truncated-dense-results-with-code", ignored + b"[[x]] " * ((MAX_INPUT - len(ignored)) // 6), view(("第 2 行 · 链接 · x",) * 24, more=True)
    yield "dense-plain-markdown-no-target", b"# Title\n" * (MAX_INPUT // 8), view()
    headings = b"# Title\n" * 1024
    yield "exact-structure-budget", headings + b"[[x]]", view(("第 1025 行 · 链接 · x",))
    yield "one-over-structure-budget", headings + b"\n[[x]]", "MARKDOWN_COMPLEXITY_LIMIT"
    yield "dense-formatting-rejected-with-readable-error", b"*a* " * ((MAX_INPUT - 8) // 4) + b"\n\n[[x]]", "MARKDOWN_COMPLEXITY_LIMIT"
    yield "ignore-long-link", b"[[" + b"x" * 257 + b"]]", view()


def wire(module, payload):
    descriptor = dict(resourceId="12121212-1212-4212-8212-121212121212", byteLength=len(payload),
                      mimeType="text/markdown", contentVersion=digest(payload))
    common = dict(pluginId=PLUGIN, capabilityId=CAPABILITY, sceneId="programming", input={})
    direct = compact(dict(**common, commandId=None, resourceInputProfile=PROFILE,
                          resources=[dict(index=0, **descriptor)]))
    header = compact(dict(profile=PROFILE, request=dict(workerKind="wasi", workerPath="", **common),
                          module=dict(byteLength=len(module), sha256=digest(module)), resources=[descriptor]))
    return direct, b"ZIRW\0\0\0\x02" + struct.pack("<I", len(header)) + header + module + payload


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("native", "module", "worker", "evidence"):
        parser.add_argument("--" + option, type=Path, required=True)
    args = parser.parse_args()
    module = args.module.read_bytes()
    cases, failures = [], []
    with TemporaryDirectory() as folder:
        local = Path(folder) / "note.md"
        for name, payload, expected in fixtures():
            local.write_bytes(payload)
            native_input, worker_input = wire(module, payload)
            try:
                native = invoke([args.native, local], native_input)
                response = invoke([args.worker, "--zicode-plugin-worker"], worker_input)
                assert response["ok"], response
                result = response["result"]
                assert result == native and len(compact(result)) <= MAX_RESULT
                if isinstance(expected, str):
                    assert not result["ok"] and result["data"] is None and result["error"]["code"] == expected, result
                else:
                    assert result == dict(contractVersion=CONTRACT, ok=True, data=expected, error=None), result
                assert local.read_bytes() == payload
            except Exception as failure:
                failures.append(dict(case=name, error=str(failure)[:800]))
                print(f"FAIL {name} {str(failure)[:270]}", flush=True)
            else:
                cases.append(dict(case=name, inputBytes=len(payload), inputSha256=digest(payload),
                                  outputSha256=digest(compact(result)), ok=result["ok"]))
                print(f"PASS {name}", flush=True)
    args.evidence.write_text(json.dumps(dict(workerProfile=PROFILE, passed=len(cases), wasmSha256=digest(module),
        workerSha256=digest(args.worker.read_bytes()), cases=cases, failures=failures), ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    raise SystemExit(bool(failures))


if __name__ == "__main__":
    main()
