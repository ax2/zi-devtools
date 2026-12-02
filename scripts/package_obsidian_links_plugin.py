"""Freeze the bounded, read-only Obsidian wikilink preview candidate."""

from datetime import datetime, timezone
import json
from pathlib import Path
import shutil
import subprocess

from package_disk_inspector_plugin import dump, integer, obj, string
from package_duplicate_files_plugin import candidate_arguments
from verify_obsidian_links_plugin import CAPABILITY, CONTRACT, MAX_RESULT, PLUGIN, PROFILE, compact, digest, fixtures

ROOT = Path(__file__).resolve().parents[1]
VERSION = "0.1.1"
SOURCE = "obsidian-vault"
TITLE = "预览 Obsidian 文件双链"
SCOPE = "确认一份最多 32 KiB 的本机 Markdown，查看双链、锚点、别名和嵌入引用的文本清单。"


def manifest():
    boolean = {"type":"boolean"}
    null = {"type":"null"}
    contract = {"type":"string", "const":CONTRACT}
    success = obj(contractVersion=contract, ok=dict(boolean, const=True),
                  data=obj(text=string(8192), shownLinks=integer(24), truncated=boolean), error=null)
    failure = obj(contractVersion=contract, ok=dict(boolean, const=False), data=null, error=obj(code=string(32), message=string(256)))
    return dict(schemaVersion=2, id=PLUGIN, name="ZiDevTools Obsidian Wikilink Preview", displayName=TITLE, description=SCOPE,
        version=VERSION, publisher="zicode", license="MIT",
        engines={"zicode":">=0.7.2 <1.0.0", "pluginApi":"^1.0.0"},
        requiredProfiles={"resource.input.types.v1":"=1.0.0-preview.1",
                          "output.schema.v1":"=1.0.0-rc.1", "tool.directory.v1":"=1.0.0-preview.1"},
        activationEvents=["onCapability:" + CAPABILITY],
        runtime={"wasi":"runtime/tools.wasm", "resourceInputProfile":PROFILE},
        contributes=dict(activities=[], views=[], commands=[], piTools=[], capabilities=[dict(
            id=CAPABILITY, title=TITLE, description=SCOPE,
            resourceInputMimeTypes=["text/markdown", "text/plain", "application/octet-stream"], inputSchema=obj(),
            outputSchema={"type":"object", "oneOf":[success, failure]}, maxResultBytes=MAX_RESULT,
            directory=dict(categoryId="files", aliases=["Obsidian 双链", "Markdown 双链清单", "Wikilink preview"], description=SCOPE))]),
        permissions=dict(required=[dict(name="resource.read", reason="读取本次明确确认的 Markdown 快照。")], optional=[]))


def main():
    parser, args = candidate_arguments(__doc__)
    if len(args.candidate) != 2 or not args.candidate.isascii() or not args.candidate.isdecimal():
        parser.error("use a two-digit candidate number")
    package = ROOT / "release/plugin-candidates" / f"obsidian-links-{VERSION}-candidate-{args.candidate}"
    receipt = package.with_name(package.name + "-verification.json")
    if package.exists() or receipt.exists():
        parser.error("package and receipt must be new")
    module = args.module.read_bytes()
    proof = json.loads(args.evidence.read_text(encoding="utf-8"))
    expected = [(name, len(payload), digest(payload), not isinstance(result, str)) for name, payload, result in fixtures()]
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
    shutil.copyfile(ROOT / "plugins/obsidian-links/README.md", package / "README.md")
    (package / "NOTICE").write_text("ZiDevTools is MIT. Dependency notices retain their licenses.\n", encoding="utf-8")
    dump(package / "plugin.json", manifest())
    dump(package / "catalog.json", dict(contract="zicode.devtools-plugin/1.0.0-rc.1", packageId=PLUGIN, packageVersion=VERSION,
        deliveryStatus="unsigned_provider_candidate_not_host_accepted",
        tools=[dict(sourceToolId=SOURCE, capabilityId=CAPABILITY, title=TITLE, status="candidate", inputProfile=PROFILE, scope=SCOPE)]))
    dump(package / "fixtures.json", dict(generator="scripts/verify_obsidian_links_plugin.py",
        cases=[dict(id=name, inputBytes=size, inputSha256=sha, ok=ok) for name, size, sha, ok in expected]))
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
