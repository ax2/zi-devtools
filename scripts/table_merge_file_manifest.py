"""Build the provider manifest for independently approved table input files."""
import json
from pathlib import Path

PLUGIN = "com.zicode.devtools.table-merge-file"
PREFIX = "devtools.table-merge-file."
PROFILE = "resource.wasi.table-merge.v1"
INPUT = "resource.wasi.input.draft2"
OUTPUT = "resource.wasi.output.draft1"
VERSION = "0.1.0"
FILE_BYTES = 64 * 1024
RESULT_BYTES = 256 * 1024
INPUT_MIME = ["application/octet-stream", "application/json", "text/plain", "text/csv",
              "text/tab-separated-values"]
MODES = {"left": "左连接", "inner": "内连接", "append": "按行追加", "columns": "按行号拼列"}
SCOPE = ("分别确认左表和右表，选择各自格式并合并。每份输入文件最多 65,536 字节。"
         "密集行或重复键展开可能先达到计算或结果上限。结果可分别确认为新的 CSV 或列式 JSON。")


def object_schema(fields, required=None):
    return {"type": "object", "properties": fields,
            "required": list(fields) if required is None else required, "additionalProperties": False}


def string(length):
    return {"type": "string", "maxLength": length}


def count(maximum):
    return {"type": "integer", "minimum": 0, "maximum": maximum}


def capability(mode, label):
    input_schema = object_schema({
        "leftFormat": {"type": "string", "enum": ["csv", "tsv", "json"], "title": "左表格式"},
        "rightFormat": {"type": "string", "enum": ["csv", "tsv", "json"], "title": "右表格式"},
        "leftKey": {**string(1024), "title": "左表关联列"},
        "rightKey": {**string(1024), "title": "右表关联列"},
    }, ["leftFormat", "rightFormat"])
    metadata = object_schema({
        "text": string(4096),
        "sourceByteCounts": {"type": "array", "items": count(FILE_BYTES), "minItems": 2, "maxItems": 2},
        "leftRows": count(10000), "rightRows": count(10000),
        "outputRows": count(10000), "outputColumns": count(128),
        "csvBytes": count(RESULT_BYTES), "jsonBytes": count(RESULT_BYTES),
    })
    outcome = {"type": "object", "oneOf": [
        object_schema({"ok": {"type": "boolean", "const": True}, "data": metadata, "error": {"type": "null"}}),
        object_schema({"ok": {"type": "boolean", "const": False}, "data": {"type": "null"},
                       "error": object_schema({"code": string(40), "message": string(240)})}),
    ]}
    return {
        "id": PREFIX + mode, "title": label + "（表格文件）", "description": SCOPE,
        "executionProfile": PROFILE, "resourceInputMin": 2, "resourceInputMax": 2,
        "resourceInputMimeTypes": INPUT_MIME, "inputSchema": input_schema, "outputSchema": outcome,
        "maxResultBytes": 8192,
        "directory": {"categoryId": "files", "aliases": ["两表合并", "CSV Merge", "Join Tables"]},
    }


def manifest():
    return {
        "schemaVersion": 2, "id": PLUGIN, "name": "ZiDevTools Table Merge Files",
        "displayName": "两表合并（文件）", "description": SCOPE, "version": VERSION,
        "publisher": "zicode", "license": "MIT",
        "engines": {"zicode": ">=0.7.2 <1.0.0", "pluginApi": "^1.0.0"},
        "requiredProfiles": {
            PROFILE: "=1.0.0-preview.1", "resource.input.types.v1": "=1.0.0-preview.1",
            "resource.output.types.v1": "=1.0.0-preview.1", "tool.directory.v1": "=1.0.0-preview.1",
            "output.schema.v1": "=1.0.0-rc.1",
        },
        "activationEvents": ["onCapability:" + PREFIX + mode for mode in MODES],
        "runtime": {"wasi": "runtime/tools.wasm", "resourceInputProfile": INPUT,
                    "resourceOutputProfile": OUTPUT},
        "contributes": {"activities": [], "views": [], "commands": [], "piTools": [],
                        "capabilities": [capability(mode, label) for mode, label in MODES.items()]},
        "permissions": {"required": [{"name": "resource.read", "reason": "读取本次分别确认的两份表格快照。"}],
                        "optional": []},
    }


def dump(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    import sys

    if len(sys.argv) != 2:
        sys.exit("Usage: python table_merge_file_manifest.py <new-plugin.json>")
    with Path(sys.argv[1]).open("x", encoding="utf-8") as destination:
        json.dump(manifest(), destination, ensure_ascii=False, indent=2)
        destination.write("\n")