"""Compare a bounded OpenAPI draft across native Rust and the production Windows Worker."""

import argparse
import json
from pathlib import Path
import struct
from tempfile import TemporaryDirectory

from verify_flow_recipe_plugin import compact, digest, invoke

PLUGIN = "com.zicode.devtools.openapi-draft"
CAPABILITY = "devtools.openapi.request.preview"
PROFILE = "resource.wasi.input.draft2"
CONTRACT = "1.0.0-rc.1"
MAX_INPUT = 64 * 1024
MAX_RESULT = 48 * 1024


def spec(operation, *, path="/items", version="3.0.3", **root):
    return compact(dict(openapi=version, info=dict(title="Synthetic", version="1"),
                        paths={path: operation}, **root))


def view(method, path, *, fields=(), body=None, security=False):
    auth = "有" if security else "无"
    text = f"请求草稿 · {method} {path}\n认证方案声明：{auth}\n"
    text += "".join(line + "\n" for line in fields)
    if body:
        status, media = body
        text += f"请求正文 · {status} · {', '.join(media)}\n"
    return dict(text=text, parameterCount=len(fields), bodyMediaCount=len(body[1]) if body else 0,
                securityDeclared=security)


def fixtures():
    yield "short-get-draft", spec(dict(get={})), "GET", "/items", view("GET", "/items")
    document = spec(dict(parameters=[dict(name="id", **{"in":"path"}, required=True),
                                      dict(name="X-Api-Key", **{"in":"header"})],
                         post=dict(security=[], parameters=[dict(name="x-api-key", **{"in":"header"}, required=True,
                                                                  example="never-echo-test")],
                                   requestBody={"$ref":"#/components/requestBodies/Post"})),
                    path="/items/{id}", version="3.1.0", security=[dict(Bearer=[])],
                    servers=[dict(url="https://example.invalid/never-echo-test")],
                    components=dict(requestBodies=dict(Post=dict(required=True, content={"application/json":dict(
                        example=dict(secret="never-echo-test"))}))))
    yield "overrides-redacts-and-local-body-reference", b"\xef\xbb\xbf" + document, "POST", "/items/{id}", view(
        "POST", "/items/{id}", fields=("header x-api-key · 必填 · 敏感", "path id · 必填"),
        body=("必填", ("application/json",)),
    )
    local = spec(dict(get=dict(parameters=[{"$ref":"#/components/parameters/q"}])), security=[dict(ApiKey=[])],
                 components=dict(parameters=dict(q=dict(name="用户令牌", **{"in":"cookie"}))))
    yield "utf8-local-parameter-and-global-security", local, "GET", "/items", view(
        "GET", "/items", fields=("cookie 用户令牌 · 可选 · 敏感",), security=True
    )
    yield "missing-operation", spec(dict(post={})), "GET", "/items", "OPERATION_NOT_FOUND"
    yield "absolute-and-query-rejected", spec(dict(get={})), "GET", "/items?private=never-echo-test", "INVALID_SELECTOR"
    yield "reject-unsupported-version", spec(dict(get={}), version="3.2.0"), "GET", "/items", "UNSUPPORTED_OPENAPI_VERSION"
    yield "reject-duplicate-json", b'{"openapi":"3.0.3","paths":{},"p\\u0061ths":{}}', "GET", "/items", "INVALID_JSON"
    yield "reject-invalid-utf8", b"\xff", "GET", "/items", "INVALID_UTF8"
    yield "no-remote-or-file-reference", spec(dict(get=dict(parameters=[{"$ref":"file:///do-not-open.json"}]))), "GET", "/items", "UNSUPPORTED_REFERENCE"
    yield "no-cyclic-reference", spec(dict(get=dict(parameters=[{"$ref":"#/components/parameters/R"}])),
        components=dict(parameters=dict(R={"$ref":"#/components/parameters/R"}))), "GET", "/items", "UNSUPPORTED_REFERENCE"
    yield "reject-malformed-pointer-escape", spec(dict(get=dict(parameters=[{"$ref":"#/components/parameters/q~3"}])),
        components=dict(parameters={"q~3":dict(name="q", **{"in":"query"})})), "GET", "/items", "UNSUPPORTED_REFERENCE"
    yield "no-unresolved-path-reference", spec({"$ref":"#/components/pathItems/P"}), "GET", "/items", "UNSUPPORTED_REFERENCE"
    yield "bad-path-parameter", spec(dict(get=dict(parameters=[dict(name="id", **{"in":"path"})]))), "GET", "/items", "INVALID_OPERATION"
    yield "duplicate-header-identity", spec(dict(get=dict(parameters=[dict(name="Name", **{"in":"header"}),
        dict(name="name", **{"in":"header"})]))), "GET", "/items", "INVALID_OPERATION"
    source = spec(dict(get={}))
    yield "exact-byte-limit", source.ljust(MAX_INPUT, b" "), "GET", "/items", view("GET", "/items")
    yield "one-byte-over-limit", source.ljust(MAX_INPUT + 1, b" "), "GET", "/items", "INPUT_TOO_LARGE"
    dense = spec(dict(get={}), **{"x-property": [dict(x=i) for i in range(2100)]})
    yield "reject-dense-structure", dense, "GET", "/items", "SPEC_COMPLEXITY_LIMIT"
    boundary = spec(dict(get={}), **{"x-property": [dict(x=i) for i in range(750)]})
    yield "dense-accepted-structure", boundary, "GET", "/items", view("GET", "/items")
    fields = [dict(name=f"field-{i:02}", **{"in":"query"}) for i in range(32)]
    yield "max-field-count", spec(dict(get=dict(parameters=fields))), "GET", "/items", view(
        "GET", "/items", fields=tuple(f"query field-{i:02} · 可选" for i in range(len(fields))))
    yield "one-over-field-count", spec(dict(get=dict(parameters=fields + [dict(name="last", **{"in":"query"})]))), "GET", "/items", "SPEC_COMPLEXITY_LIMIT"


def wire(module, payload, method, path):
    descriptor = dict(resourceId="12121212-1212-4212-8212-121212121212", byteLength=len(payload),
                      mimeType="application/json", contentVersion=digest(payload))
    common = dict(pluginId=PLUGIN, capabilityId=CAPABILITY, sceneId="programming", input=dict(method=method, path=path))
    native = compact(dict(**common, commandId=None, resourceInputProfile=PROFILE,
                          resources=[dict(index=0, **descriptor)]))
    header = compact(dict(profile=PROFILE, request=dict(workerKind="wasi", workerPath="", **common),
                          module=dict(byteLength=len(module), sha256=digest(module)), resources=[descriptor]))
    return native, b"ZIRW\0\0\0\x02" + struct.pack("<I", len(header)) + header + module + payload


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("native", "module", "worker", "evidence"):
        parser.add_argument("--" + option, type=Path, required=True)
    args = parser.parse_args()
    module = args.module.read_bytes()
    cases, failures = [], []
    with TemporaryDirectory() as folder:
        local = Path(folder) / "openapi.json"
        for name, payload, method, path, expected in fixtures():
            local.write_bytes(payload)
            native_input, worker_input = wire(module, payload, method, path)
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
                assert b"never-echo-test" not in compact(result)
                assert local.read_bytes() == payload
            except Exception as failure:
                failures.append(dict(case=name, error=str(failure)[:800]))
                print(f"FAIL {name} {str(failure)[:265]}", flush=True)
            else:
                cases.append(dict(case=name, inputBytes=len(payload), inputSha256=digest(payload),
                                  outputSha256=digest(compact(result)), ok=result["ok"]))
                print(f"PASS {name}", flush=True)
    args.evidence.write_text(json.dumps(dict(workerProfile=PROFILE, passed=len(cases), wasmSha256=digest(module),
        workerSha256=digest(args.worker.read_bytes()), cases=cases, failures=failures), ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    raise SystemExit(bool(failures))


if __name__ == "__main__":
    main()
