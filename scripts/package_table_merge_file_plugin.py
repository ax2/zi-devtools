"""Freeze an unsigned table-merge candidate after exact Windows Worker verification."""
from datetime import datetime, timezone
import json
from pathlib import Path
import shutil
import subprocess

from package_duplicate_files_plugin import candidate_arguments
from table_merge_file_manifest import INPUT, MODES, OUTPUT, PLUGIN, PREFIX, PROFILE, SCOPE, VERSION, dump, manifest
from verify_table_merge_file_plugin import CSV, JSON, WORKER_REJECTIONS, compact, csv_cells, csv_table, digest, fixtures

ROOT = Path(__file__).resolve().parents[1]


def expect_inputs(sources):
    return [{"mime":mime, "bytes":len(raw), "sha256":digest(raw)} for mime,raw in sources]


def verified(module, evidence):
    if not 0 < len(module) <= 2 * 1024 * 1024:
        return False
    identity = {"plugin":PLUGIN,"wasmBytes":len(module),"wasmSha256":digest(module),
                "inputProfile":INPUT,"outputProfile":OUTPUT,"executionProfile":PROFILE}
    if any(evidence.get(key) != value for key,value in identity.items()):
        return False
    windows_worker = evidence.get("workerSha256","")
    if len(windows_worker) != 64 or any(code not in "0123456789abcdef" for code in windows_worker):
        return False
    cases = list(fixtures())
    actual_cases = evidence.get("cases", [])
    if len(cases) != len(actual_cases):
        return False
    for case, (name, mode, options, sources, expectation) in zip(actual_cases, cases, strict=True):
        if (case.get("case"),case.get("mode"),case.get("options"),case.get("inputs")) != (
            name,mode,options,expect_inputs(sources)
        ):
            return False
        if isinstance(expectation, str):
            worker_error = WORKER_REJECTIONS.get(name)
            if ((case.get("error") or {}).get("code") != (worker_error or expectation)
                    or case.get("outputs") != [] or case.get("failureStage") != ("worker" if worker_error else "guest")):
                return False
        else:
            headers, rows = expectation
            # serde derives field order from Dataset; compact raw JSON is lossless and deterministic.
            exports = [(CSV, csv_table(headers,csv_cells(rows))), (JSON, compact({"headers":headers,"rows":rows}))]
            if case.get("error") is not None or case.get("outputs") != expect_inputs(exports):
                return False
    return True


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def main():
    parser,args = candidate_arguments(__doc__)
    if len(args.candidate) != 2 or not args.candidate.isascii() or not args.candidate.isdecimal():
        parser.error("use a new two-digit candidate number")
    package = ROOT / "release/plugin-candidates" / f"table-merge-file-{VERSION}-candidate-{args.candidate}"
    receipt = package.with_name(package.name + "-verification.json")
    if package.exists() or receipt.exists():
        parser.error("candidate and receipt must be new")
    module = args.module.read_bytes()
    evidence = json.loads(args.evidence.read_text(encoding="utf-8"))
    if not verified(module,evidence):
        parser.error("Windows Worker evidence does not match the module or fixed fixtures")
    if git("status","--porcelain"):
        parser.error("commit source before freezing this candidate")
    (package / "runtime").mkdir(parents=True)
    (package / "runtime/tools.wasm").write_bytes(module)
    shutil.copyfile(ROOT / "LICENSE", package / "LICENSE")
    shutil.copyfile(ROOT / "plugins/table-merge-file/README.md", package / "README.md")
    (package / "NOTICE").write_text("ZiDevTools is MIT. Dependencies retain their own licenses.\n",encoding="utf-8")
    dump(package / "plugin.json",manifest())
    dump(package / "catalog.json",{"contract":"zicode.devtools-plugin/1.0.0-rc.1","packageId":PLUGIN,
        "packageVersion":VERSION,"deliveryStatus":"unsigned_provider_candidate_not_host_accepted","tools":[
            {"sourceToolId":"csv-merge","capabilityId":PREFIX + mode,"title":label,"status":"candidate",
             "inputProfile":INPUT,"scope":SCOPE} for mode,label in MODES.items()]})
    dump(package / "fixtures.json",{"generator":"scripts/verify_table_merge_file_plugin.py","cases":evidence["cases"]})
    dump(package / "provenance.json",{"sourceRevision":git("rev-parse","HEAD"),"dirty":False,"signature":"unsigned",
        "builtAt":datetime.now(timezone.utc).isoformat(),"wasmTarget":"wasm32-wasip1","wasmProfile":"plugin",
        "moduleSha256":digest(module),"workerSha256":evidence["workerSha256"]})
    files = [{"path":path.relative_to(package).as_posix(),"size":path.stat().st_size,"sha256":digest(path.read_bytes())}
             for path in sorted(package.rglob("*")) if path.is_file()]
    index = digest(compact(files))
    dump(receipt,{"schemaVersion":1,"pluginId":PLUGIN,"packageVersion":VERSION,"signatureVerified":False,
        "directoryIndexSha256":index,"files":files,"fileCount":len(files),"totalBytes":sum(item["size"] for item in files),
        "directoryIndexEncoding":{"hash":"SHA-256","encoding":"UTF-8","content":"files array in listed order",
            "objectKeyOrder":["path","size","sha256"],"ensureAscii":False,"separators":[",",":"],"trailingNewline":False}})
    print(json.dumps({"candidate":str(package),"directoryIndexSha256":index,"files":len(files)}))


if __name__ == "__main__":
    main()