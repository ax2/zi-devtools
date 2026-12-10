use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
use zi_table_core::{
    DataFormat, Dataset,
    join::{Mode, combine_bounded},
};

const PLUGIN: &str = "com.zicode.devtools.table-merge-file";
const PREFIX: &str = "devtools.table-merge-file.";
const INPUT: &str = "resource.wasi.input.draft2";
const OUTPUT: &str = "resource.wasi.output.draft1";
pub(crate) const SETTINGS_BYTES: usize = 16 * 1024;
const KEY_BYTES: usize = 1024;
const FILE_BYTES: usize = 64 * 1024;
const RESULT_BYTES: usize = 256 * 1024;
const ACCEPTED_MIME: [&str; 5] = [
    "application/octet-stream",
    "application/json",
    "text/plain",
    "text/csv",
    "text/tab-separated-values",
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    plugin_id: String,
    scene_id: String,
    capability_id: String,
    command_id: Option<String>,
    resource_input_profile: String,
    resource_output_profile: String,
    input: Settings,
    resources: Vec<Resource>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Settings {
    left_format: Format,
    right_format: Format,
    #[serde(default)]
    left_key: String,
    #[serde(default)]
    right_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Resource {
    index: usize,
    resource_id: String,
    mime_type: String,
    byte_length: usize,
    content_version: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    Csv,
    Tsv,
    Json,
}

impl Format {
    fn parse(self, bytes: &[u8], failure: Failure) -> Result<Dataset, Failure> {
        let text = std::str::from_utf8(bytes).map_err(|_| failure)?;
        let (format, delimiter) = match self {
            Self::Csv => (DataFormat::Csv, b','),
            Self::Tsv => (DataFormat::Csv, b'\t'),
            Self::Json => (DataFormat::Json, b','),
        };
        Dataset::parse(text, format, delimiter).map_err(|_| failure)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Failure {
    code: &'static str,
    message: &'static str,
}

const REQUEST: Failure = Failure {
    code: "INVALID_REQUEST",
    message: "请选择左、右表格格式，并确认两份表格文件。关联列名最长 1024 字节。",
};
pub(crate) const RESOURCE: Failure = Failure {
    code: "INVALID_RESOURCE",
    message: "无法读取已确认的两份表格。请分别重新选择和确认左表、右表。",
};
const LIMIT: Failure = Failure {
    code: "INPUT_TOO_LARGE",
    message: "每份表格最多 64 KiB，请缩小文件范围后重试。",
};
const LEFT: Failure = Failure {
    code: "INVALID_LEFT_TABLE",
    message: "左表必须是所选格式的有效 UTF-8 表格。",
};
const RIGHT: Failure = Failure {
    code: "INVALID_RIGHT_TABLE",
    message: "右表必须是所选格式的有效 UTF-8 表格。",
};
const KEY: Failure = Failure {
    code: "INVALID_JOIN_KEY",
    message: "找不到指定的关联列。请核对左表和右表的列名。",
};
const MERGE: Failure = Failure {
    code: "TABLE_MERGE_FAILED",
    message: "无法按所选方式合并。请核对列名或行数，并检查重复键和结果规模。",
};
const OUTPUT_LIMIT: Failure = Failure {
    code: "RESULT_TOO_LARGE",
    message: "CSV 或 JSON 结果超过 256 KiB，请缩小输入范围。",
};

pub(crate) struct Output {
    pub(crate) summary: Value,
    pub(crate) csv: String,
    pub(crate) json: Vec<u8>,
}

fn selected_key<'a>(headers: &[String], key: &'a str) -> &'a str {
    if headers.iter().any(|header| header == key) {
        key
    } else {
        key.trim()
    }
}

pub(crate) fn execute(
    wire: &[u8],
    mut read: impl FnMut(usize, usize) -> Result<Vec<u8>, Failure>,
) -> Result<Output, Failure> {
    if wire.len() > SETTINGS_BYTES {
        return Err(REQUEST);
    }
    let request: Request = serde_json::from_slice(wire).map_err(|_| REQUEST)?;
    if request.plugin_id != PLUGIN
        || request.scene_id.is_empty()
        || request.command_id.is_some()
        || request.resource_input_profile != INPUT
        || request.resource_output_profile != OUTPUT
        || request.input.left_key.len() > KEY_BYTES
        || request.input.right_key.len() > KEY_BYTES
    {
        return Err(REQUEST);
    }
    let mode = match request.capability_id.strip_prefix(PREFIX) {
        Some("left") => Mode::Left,
        Some("inner") => Mode::Inner,
        Some("append") => Mode::Append,
        Some("columns") => Mode::Columns,
        _ => return Err(REQUEST),
    };
    let [left_source, right_source] = request.resources.as_slice() else {
        return Err(RESOURCE);
    };
    if left_source.resource_id == right_source.resource_id {
        return Err(RESOURCE);
    }
    for (index, source) in request.resources.iter().enumerate() {
        if source.index != index
            || source.resource_id.is_empty()
            || source.content_version.len() != 64
            || !source
                .content_version
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
            || !ACCEPTED_MIME.contains(&source.mime_type.as_str())
        {
            return Err(RESOURCE);
        }
        if source.byte_length > FILE_BYTES {
            return Err(LIMIT);
        }
    }

    let input = request.input;
    let left = input
        .left_format
        .parse(&read(0, left_source.byte_length)?, LEFT)?;
    let right = input
        .right_format
        .parse(&read(1, right_source.byte_length)?, RIGHT)?;
    let left_key = selected_key(&left.headers, &input.left_key);
    let right_key = selected_key(&right.headers, &input.right_key);
    let key = if left_key.is_empty() {
        0
    } else {
        left.headers
            .iter()
            .position(|header| header == left_key)
            .ok_or(KEY)?
    };
    if matches!(mode, Mode::Left | Mode::Inner)
        && !right_key.is_empty()
        && !right.headers.iter().any(|column| column == right_key)
    {
        return Err(KEY);
    }
    let result = combine_bounded(
        &left,
        &right,
        mode,
        key,
        right_key,
        &AtomicBool::new(false),
        RESULT_BYTES,
    )
    .map_err(|_| MERGE)?;
    let indices: Vec<_> = (0..result.data.rows.len()).collect();
    let csv = result
        .data
        .export(&indices, DataFormat::Csv, b',')
        .map_err(|_| OUTPUT_LIMIT)?;
    let json = serde_json::to_vec(&result.data).map_err(|_| OUTPUT_LIMIT)?;
    if csv.len() > RESULT_BYTES || json.len() > RESULT_BYTES {
        return Err(OUTPUT_LIMIT);
    }
    let summary = json!({
        "text": result.report,
        "sourceByteCounts": [left_source.byte_length, right_source.byte_length],
        "leftRows": left.rows.len(),
        "rightRows": right.rows.len(),
        "outputRows": result.data.rows.len(),
        "outputColumns": result.data.headers.len(),
        "csvBytes": csv.len(),
        "jsonBytes": json.len(),
    });
    Ok(Output { summary, csv, json })
}

pub(crate) fn response(result: Result<Value, Failure>) -> Value {
    match result {
        Ok(data) => json!({"ok":true,"data":data,"error":null}),
        Err(error) => json!({"ok":false,"data":null,"error":error}),
    }
}

#[cfg(test)]
mod tests;
