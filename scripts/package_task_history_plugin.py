"""Freeze the verified offline task history plugin and its independent receipt."""

from datetime import datetime, timezone
import json
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from package_disk_inspector_plugin import dump, integer, obj, string
from package_duplicate_files_plugin import candidate_arguments
from verify_task_history_plugin import (
    CAPABILITY, CONTRACT, MAX_RESULT, MIME, PLUGIN, PROFILE, SCOPE, TITLE, check, compact, digest, vectors,
)


ROOT = Path(__file__).resolve().parents[1]
VERSION = "0.1.0"
SOURCE = "task-center"


def manifest():
    null = {"type": "null"}
    contract = {"type": "string", "const": CONTRACT}
    fields = obj(
        schemaVersion={"type": "integer", "const": 1}, recordCount=integer(1000),
        done=integer(1000), failed=integer(1000), cancelled=integer(1000),
        totalElapsedMs=string(22), longestElapsedMs=string(19), text=string(512),
    )
    ok = obj(contractVersion=contract, ok={"type": "boolean", "const": True}, data=fields, error=null)
    failure = obj(
        contractVersion=contract, ok={"type": "boolean", "const": False}, data=null,
        error=obj(code=string(40), message=string(256)),
    )
    capability = dict(
        id=CAPABILITY, title=TITLE, description=SCOPE,
        resourceInputMimeTypes=["application/octet-stream", MIME],
        inputSchema=obj(), outputSchema={"type": "object", "oneOf": [ok, failure]},
        maxResultBytes=MAX_RESULT,
        directory=dict(categoryId="files", aliases=["任务历史检查", "ZiDevTools Task History"], description=SCOPE),
    )
    return dict(
        schemaVersion=2, id=PLUGIN, name="ZiDevTools Task History Inspector", displayName=TITLE,
        description=SCOPE, version=VERSION, publisher="zicode", license="MIT",
        engines={"zicode": ">=0.7.2 <1.0.0", "pluginApi": "^1.0.0"},
        requiredProfiles={
            "resource.input.types.v1": "=1.0.0-preview.1",
            "output.schema.v1": "=1.0.0-rc.1",
            "tool.directory.v1": "=1.0.0-preview.1",
        },
        activationEvents=["onCapability:" + CAPABILITY],
        runtime={"wasi": "runtime/tools.wasm", "resourceInputProfile": PROFILE},
        contributes=dict(activities=[], views=[], commands=[], piTools=[], capabilities=[capability]),
        permissions=dict(required=[dict(name="resource.read", reason="读取本次明确确认的静态任务历史。")], optional=[]),
    )


def main():
    parser, args = candidate_arguments(__doc__)
    if len(args.candidate) != 2 or not args.candidate.isascii() or not args.candidate.isdecimal():
        parser.error("use a two-digit candidate number")
    package = ROOT / "release/plugin-candidates" / f"task-history-{VERSION}-candidate-{args.candidate}"
    receipt = package.with_name(package.name + "-verification.json")
    if package.exists() or receipt.exists():
        parser.error("package and receipt must be new")

    module = args.module.read_bytes()
    proof = json.loads(args.evidence.read_text(encoding="utf8"))
    if (not 0 < len(module) <= 2 * 1024 * 1024 or proof["wasmSha256"] != digest(module)
            or proof["moduleBytes"] != len(module) or proof["workerProfile"] != PROFILE):
        parser.error("module does not match the verified Worker receipt")
    with TemporaryDirectory(dir=args.evidence.parent) as scratch:
        for row, (name, raw, expected, _, _) in zip(proof["cases"], vectors(Path(scratch)), strict=True):
            check(row["result"], expected)
            if (row["case"] != name or row["inputSha256"] != digest(raw) or row["inputBytes"] != len(raw)
                    or len(compact(row["result"])) > MAX_RESULT):
                parser.error("fixed conformance fixture mismatch")

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()

    if git("status", "--porcelain", "--untracked-files=no"):
        parser.error("commit source before freezing")
    (package / "runtime").mkdir(parents=True)
    (package / "runtime/tools.wasm").write_bytes(module)
    shutil.copyfile(ROOT / "LICENSE", package / "LICENSE")
    shutil.copyfile(ROOT / "plugins/task-history/README.md", package / "README.md")
    (package / "NOTICE").write_text("ZiDevTools is MIT. SQLite 3.46.0 is in the public domain.\n", encoding="utf8")
    dump(package / "plugin.json", manifest())
    dump(package / "catalog.json", dict(
        contract="zicode.devtools-plugin/1.0.0-rc.1", packageId=PLUGIN, packageVersion=VERSION,
        deliveryStatus="unsigned_provider_candidate_not_host_accepted",
        tools=[dict(sourceToolId=SOURCE, capabilityId=CAPABILITY, title=TITLE,
                    status="candidate", inputProfile=PROFILE, scope=SCOPE)],
    ))
    dump(package / "fixtures.json", dict(generator="scripts/verify_task_history_plugin.py", cases=proof["cases"]))
    dump(package / "provenance.json", dict(
        sourceRevision=git("rev-parse", "HEAD"), dirty=False, signature="unsigned",
        builtAt=datetime.now(timezone.utc).isoformat(), wasmTarget="wasm32-wasip1", wasmProfile="plugin",
        moduleSha256=digest(module), workerVerification=proof,
    ))
    files = [
        dict(path=item.relative_to(package).as_posix(), size=item.stat().st_size, sha256=digest(item.read_bytes()))
        for item in sorted(package.rglob("*")) if item.is_file()
    ]
    index = digest(json.dumps(files, ensure_ascii=False, separators=(",", ":")).encode())
    dump(receipt, dict(
        schemaVersion=1, pluginId=PLUGIN, packageVersion=VERSION, signatureVerified=False,
        directoryIndexSha256=index, files=files, fileCount=len(files), totalBytes=sum(item["size"] for item in files),
        directoryIndexEncoding=dict(
            hash="SHA-256", encoding="UTF-8", content="files array in listed order",
            objectKeyOrder=["path", "size", "sha256"], ensureAscii=False, separators=[",", ":"], trailingNewline=False,
        ),
    ))
    print(json.dumps(dict(candidate=str(package), directoryIndexSha256=index, files=len(files))))


if __name__ == "__main__":
    main()
