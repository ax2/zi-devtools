"""Freeze a file search candidate after native/WASI conformance."""

from datetime import datetime, timezone
import json
from pathlib import Path
import shutil
import subprocess

from package_disk_inspector_plugin import dump, integer, obj, string
from package_duplicate_files_plugin import candidate_arguments
from verify_file_search_plugin import CAPABILITY, CONTRACT, MAX_RESULT, PLUGIN, PROFILE, TEXT, compact, digest, fixtures

ROOT = Path(__file__).resolve().parents[1]
SOURCE = "file-search"
VERSION = "0.1.0"
TITLE = "搜索本机文本文件"
SCOPE = "在一至两份已确认的 UTF-8 文本快照里查找字面关键词，显示行号和摘录。文件累计最多 128 KiB。"


def manifest():
    flag = {"type":"boolean"}
    null = {"type":"null"}
    contract = {"type":"string", "const":CONTRACT}
    data = obj(text=string(8192), matchedLinesLowerBound=integer(33), shownLines=integer(32), truncated=flag)
    success = obj(contractVersion=contract, ok=dict(flag, const=True), data=data, error=null)
    failure = obj(contractVersion=contract, ok=dict(flag, const=False), data=null, error=obj(code=string(32), message=string(256)))
    query = dict(string(128), minLength=1, title="关键词", description="区分大小写。请输入一行非空关键词，最多 128 个 UTF-8 字节。")
    return dict(
        schemaVersion=2, id=PLUGIN, name="ZiDevTools File Text Search", displayName=TITLE, description=SCOPE,
        version=VERSION, publisher="zicode", license="MIT",
        engines={"zicode":">=0.7.2 <1.0.0", "pluginApi":"^1.0.0"},
        requiredProfiles={"resource.input.types.v1":"=1.0.0-preview.1",
                          "output.schema.v1":"=1.0.0-rc.1", "tool.directory.v1":"=1.0.0-preview.1"},
        activationEvents=["onCapability:" + CAPABILITY],
        runtime={"wasi":"runtime/tools.wasm", "resourceInputProfile":PROFILE},
        contributes=dict(activities=[], views=[], commands=[], piTools=[], capabilities=[dict(
            id=CAPABILITY, title=TITLE, description=SCOPE, resourceInputMax=2,
            resourceInputMimeTypes=[TEXT, "application/octet-stream"], inputSchema=obj(query=query),
            outputSchema={"type":"object", "oneOf":[success, failure]}, maxResultBytes=MAX_RESULT,
            directory=dict(categoryId="files", aliases=["文件内容检索", "查找日志文字", "File text search"], description=SCOPE))]),
        permissions=dict(required=[dict(name="resource.read", reason="只读取此次确认的本机文本文件快照。")], optional=[]),
    )


def main():
    parser, args = candidate_arguments(__doc__)
    if len(args.candidate) != 2 or not args.candidate.isascii() or not args.candidate.isdecimal():
        parser.error("use a two-digit candidate number")
    package = ROOT / "release/plugin-candidates" / f"{SOURCE}-{VERSION}-candidate-{args.candidate}"
    receipt = package.with_name(package.name + "-verification.json")
    if package.exists() or receipt.exists():
        parser.error("package and receipt must be new")
    module = args.module.read_bytes()
    proof = json.loads(args.evidence.read_text(encoding="utf-8"))
    vectors = list(fixtures())
    expected = [(name, [dict(byteLength=len(item), sha256=digest(item)) for item in sources], not isinstance(result, str))
                for name, sources, _, result in vectors]
    actual = [(case["case"], case["sources"], case["ok"]) for case in proof["cases"]]
    if (not 0 < len(module) <= 2 * 1024 * 1024 or proof["wasmSha256"] != digest(module)
            or proof["workerProfile"] != PROFILE or not proof["rejectedCorruptSnapshot"] or proof["failures"]
            or proof["passed"] != len(vectors) or actual != expected):
        parser.error("module or fixed conformance vectors differ")

    def git(*arguments):
        return subprocess.check_output(["git", *arguments], cwd=ROOT, text=True).strip()

    if git("status", "--porcelain", "--untracked-files=no"):
        parser.error("commit source before freezing")
    (package / "runtime").mkdir(parents=True)
    (package / "runtime/tools.wasm").write_bytes(module)
    shutil.copyfile(ROOT / "LICENSE", package / "LICENSE")
    shutil.copyfile(ROOT / "plugins/file-search/README.md", package / "README.md")
    (package / "NOTICE").write_text("ZiDevTools is MIT. Dependency notices retain their licenses.\n", encoding="utf-8")
    dump(package / "plugin.json", manifest())
    dump(package / "catalog.json", dict(contract="zicode.devtools-plugin/1.0.0-rc.1", packageId=PLUGIN, packageVersion=VERSION,
        deliveryStatus="unsigned_provider_candidate_not_host_accepted",
        tools=[dict(sourceToolId=SOURCE, capabilityId=CAPABILITY, title=TITLE, status="candidate", inputProfile=PROFILE, scope=SCOPE)]))
    dump(package / "fixtures.json", dict(generator="scripts/verify_file_search_plugin.py", cases=[
        dict(id=name, sources=sources, query=query, ok=ok)
        for (name, sources, ok), (_, _, query, _) in zip(expected, vectors, strict=True)
    ]))
    dump(package / "provenance.json", dict(sourceRevision=git("rev-parse", "HEAD"), dirty=False, signature="unsigned",
        builtAt=datetime.now(timezone.utc).isoformat(), wasmTarget="wasm32-wasip1", wasmProfile="plugin",
        moduleSha256=digest(module), workerVerification=proof))
    files = [dict(path=path.relative_to(package).as_posix(), size=path.stat().st_size, sha256=digest(path.read_bytes()))
             for path in sorted(package.rglob("*")) if path.is_file()]
    index = digest(compact(files))
    dump(receipt, dict(schemaVersion=1, pluginId=PLUGIN, packageVersion=VERSION, signatureVerified=False,
        directoryIndexSha256=index, files=files, fileCount=len(files), totalBytes=sum(file["size"] for file in files),
        directoryIndexEncoding=dict(hash="SHA-256", encoding="UTF-8", content="files array in listed order",
            objectKeyOrder=["path", "size", "sha256"], ensureAscii=False, separators=[",", ":"], trailingNewline=False)))
    print(json.dumps(dict(candidate=str(package), directoryIndexSha256=index, files=len(files))))


if __name__ == "__main__":
    main()
