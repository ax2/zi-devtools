"""Freeze a local OpenAPI request draft candidate with its Windows Worker proof."""

from datetime import datetime, timezone
import json
from pathlib import Path
import shutil
import subprocess

from package_disk_inspector_plugin import dump, integer, obj, string
from package_duplicate_files_plugin import candidate_arguments
from verify_openapi_draft_plugin import CAPABILITY, CONTRACT, MAX_RESULT, PLUGIN, PROFILE, compact, digest, fixtures

ROOT = Path(__file__).resolve().parents[1]
VERSION = "0.1.0"
SOURCE = "openapi"
TITLE = "预览 OpenAPI 请求草稿"
SCOPE = "确认一份 UTF-8 OpenAPI 3.0/3.1 JSON，根据方法与相对路径查看字段名、必填状态、敏感标记和正文媒体类型。"


def manifest():
    boolean = {"type":"boolean"}
    null = {"type":"null"}
    contract = {"type":"string", "const":CONTRACT}
    success = obj(contractVersion=contract, ok=dict(boolean, const=True), data=obj(text=string(12288),
                  parameterCount=integer(32), bodyMediaCount=integer(32), securityDeclared=boolean), error=null)
    failure = obj(contractVersion=contract, ok=dict(boolean, const=False), data=null, error=obj(code=string(40), message=string(256)))
    settings = obj(method={"type":"string", "title":"HTTP 方法",
                           "enum":["GET", "PUT", "POST", "DELETE", "OPTIONS", "HEAD", "PATCH", "TRACE"]},
                   path=dict(string(256), minLength=1, title="规范内的相对路径", description="例如 /items/{id}，路径应与规范一致。"))
    return dict(schemaVersion=2, id=PLUGIN, name="ZiDevTools OpenAPI Draft Preview", displayName=TITLE, description=SCOPE,
        version=VERSION, publisher="zicode", license="MIT",
        engines={"zicode":">=0.7.2 <1.0.0", "pluginApi":"^1.0.0"},
        requiredProfiles={"resource.input.types.v1":"=1.0.0-preview.1",
                          "output.schema.v1":"=1.0.0-rc.1", "tool.directory.v1":"=1.0.0-preview.1"},
        activationEvents=["onCapability:" + CAPABILITY],
        runtime={"wasi":"runtime/tools.wasm", "resourceInputProfile":PROFILE},
        contributes=dict(activities=[], views=[], commands=[], piTools=[], capabilities=[dict(
            id=CAPABILITY, title=TITLE, description=SCOPE, resourceInputMimeTypes=["application/json", "text/plain", "application/octet-stream"],
            inputSchema=settings, outputSchema={"type":"object", "oneOf":[success, failure]}, maxResultBytes=MAX_RESULT,
            directory=dict(categoryId="files", aliases=["OpenAPI 预览", "接口请求草稿", "OpenAPI draft"], description=SCOPE))]),
        permissions=dict(required=[dict(name="resource.read", reason="读取本次明确确认的 OpenAPI JSON 快照。")], optional=[]))


def main():
    parser, args = candidate_arguments(__doc__)
    if len(args.candidate) != 2 or not args.candidate.isascii() or not args.candidate.isdecimal():
        parser.error("use a two-digit candidate number")
    package = ROOT / "release/plugin-candidates" / f"openapi-draft-{VERSION}-candidate-{args.candidate}"
    receipt = package.with_name(package.name + "-verification.json")
    if package.exists() or receipt.exists():
        parser.error("package and receipt must be new")
    module = args.module.read_bytes()
    proof = json.loads(args.evidence.read_text(encoding="utf-8"))
    vectors = list(fixtures())
    expected = [(name, len(payload), digest(payload), not isinstance(result, str)) for name, payload, _, _, result in vectors]
    actual = [(item["case"], item["inputBytes"], item["inputSha256"], item["ok"]) for item in proof["cases"]]
    if (not 0 < len(module) <= 2 * 1024 * 1024 or proof["wasmSha256"] != digest(module)
            or proof["workerProfile"] != PROFILE or proof["failures"] or proof["passed"] != len(expected) or actual != expected):
        parser.error("module or production Worker proof differs from the fixed vectors")

    def git(*arguments):
        return subprocess.check_output(["git", *arguments], cwd=ROOT, text=True).strip()

    if git("status", "--porcelain", "--untracked-files=no"):
        parser.error("commit source before freezing")
    (package / "runtime").mkdir(parents=True)
    (package / "runtime/tools.wasm").write_bytes(module)
    shutil.copyfile(ROOT / "LICENSE", package / "LICENSE")
    shutil.copyfile(ROOT / "plugins/openapi-draft/README.md", package / "README.md")
    (package / "NOTICE").write_text("ZiDevTools is MIT. Dependency notices retain their licenses.\n", encoding="utf-8")
    dump(package / "plugin.json", manifest())
    dump(package / "catalog.json", dict(contract="zicode.devtools-plugin/1.0.0-rc.1", packageId=PLUGIN, packageVersion=VERSION,
        deliveryStatus="unsigned_provider_candidate_not_host_accepted",
        tools=[dict(sourceToolId=SOURCE, capabilityId=CAPABILITY, title=TITLE, status="candidate", inputProfile=PROFILE, scope=SCOPE)]))
    dump(package / "fixtures.json", dict(generator="scripts/verify_openapi_draft_plugin.py", cases=[
        dict(id=name, inputBytes=size, inputSha256=sha, ok=ok, method=method, path=path)
        for (name, size, sha, ok), (_, _, method, path, _) in zip(expected, vectors, strict=True)]))
    dump(package / "provenance.json", dict(sourceRevision=git("rev-parse", "HEAD"), dirty=False, signature="unsigned",
        builtAt=datetime.now(timezone.utc).isoformat(), wasmTarget="wasm32-wasip1", wasmProfile="plugin",
        moduleSha256=digest(module), workerVerification=proof))
    files = [dict(path=file.relative_to(package).as_posix(), size=file.stat().st_size, sha256=digest(file.read_bytes()))
             for file in sorted(package.rglob("*")) if file.is_file()]
    index = digest(compact(files))
    dump(receipt, dict(schemaVersion=1, pluginId=PLUGIN, packageVersion=VERSION, signatureVerified=False,
        directoryIndexSha256=index, files=files, fileCount=len(files), totalBytes=sum(item["size"] for item in files),
        directoryIndexEncoding=dict(hash="SHA-256", encoding="UTF-8", content="files array in listed order",
            objectKeyOrder=["path", "size", "sha256"], ensureAscii=False, separators=[",", ":"], trailingNewline=False)))
    print(json.dumps(dict(candidate=str(package), directoryIndexSha256=index, files=len(files))))


if __name__ == "__main__":
    main()
