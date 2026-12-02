//! Search only the Host-approved resource snapshots, in selection order.

use serde::Deserialize;
use serde_json::{Value, json};
#[cfg(not(target_arch = "wasm32"))]
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::io::{Read, Write};
use zi_file_search_core::{MAX_BYTES, MAX_FILES, SearchError, search};

const PLUGIN: &str = "com.zicode.devtools.file-search";
const CAPABILITY: &str = "devtools.files.text.search";
const PROFILE: &str = "resource.wasi.input.draft2";
const CONTRACT: &str = "1.0.0-rc.1";
const MAX_REQUEST: usize = 16 * 1024;
const MAX_RESULT: usize = 48 * 1024;
type Failure = (&'static str, &'static str);

const BAD_REQUEST: Failure = ("INVALID_REQUEST", "文件内容检索请求无效。");
const BAD_RESOURCE: Failure = (
    "INVALID_RESOURCE",
    "请选择并确认一至两份不同的本机文本文件。",
);
const TOO_LARGE: Failure = ("INPUT_TOO_LARGE", "本次检索的文件合计不能超过 128 KiB。");
const READ_FAILED: Failure = ("RESOURCE_READ_FAILED", "无法读取本次确认的文本文件。");

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Request {
    plugin_id: String,
    scene_id: String,
    capability_id: String,
    command_id: Option<String>,
    input: Input,
    resource_input_profile: String,
    resource_output_profile: Option<String>,
    resources: Vec<Descriptor>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    query: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Descriptor {
    index: usize,
    resource_id: String,
    content_version: String,
    mime_type: String,
    byte_length: usize,
}

fn execute(wire: &[u8]) -> Result<Value, Failure> {
    let request: Request = serde_json::from_slice(wire).map_err(|_| BAD_REQUEST)?;
    if request.plugin_id != PLUGIN
        || request.capability_id != CAPABILITY
        || request.scene_id.is_empty()
        || request.scene_id.len() > 128
        || request.command_id.is_some()
        || request.resource_input_profile != PROFILE
        || request.resource_output_profile.is_some()
    {
        return Err(BAD_REQUEST);
    }
    let resources = &request.resources;
    if !(1..=MAX_FILES).contains(&resources.len())
        || (resources.len() == 2 && resources[0].resource_id == resources[1].resource_id)
    {
        return Err(BAD_RESOURCE);
    }
    let mut total = 0usize;
    for (index, resource) in resources.iter().enumerate() {
        if resource.index != index
            || resource.resource_id.is_empty()
            || resource.content_version.len() != 64
        {
            return Err(BAD_RESOURCE);
        }
        if !matches!(
            resource.mime_type.as_str(),
            "text/plain" | "application/octet-stream"
        ) {
            return Err(("UNSUPPORTED_MIME", "请选择 UTF-8 文本或日志文件。"));
        }
        total = total.checked_add(resource.byte_length).ok_or(TOO_LARGE)?;
        if total > MAX_BYTES {
            return Err(TOO_LARGE);
        }
    }

    let mut files = Vec::with_capacity(resources.len());
    for resource in resources {
        let bytes = read(resource.index, resource.byte_length).map_err(|_| READ_FAILED)?;
        // Studio validates the snapshot digest before exposing the WASI resource reads.
        #[cfg(not(target_arch = "wasm32"))]
        if format!("{:x}", Sha256::digest(&bytes)) != resource.content_version {
            return Err(BAD_RESOURCE);
        }
        files.push(bytes);
    }
    let snapshots = files.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let result = search(&snapshots, &request.input.query).map_err(|error| match error {
        SearchError::InvalidFileCount => BAD_RESOURCE,
        SearchError::TooLarge => TOO_LARGE,
        SearchError::InvalidQuery => (
            "INVALID_QUERY",
            "请输入一行非空关键词，最多 128 个 UTF-8 字节。",
        ),
        SearchError::InvalidUtf8 => ("INVALID_UTF8", "本次检索的文件必须使用有效的 UTF-8 编码。"),
        SearchError::ContainsNul => ("CONTAINS_NUL", "文本文件含有空字节，无法检索。"),
    })?;
    let shown = result.matches.len();
    let matched = shown + usize::from(result.truncated);
    let at_least = if result.truncated { "至少 " } else { "" };
    let mut text = format!("命中 {at_least}{matched} 行，显示 {shown} 行。\n");
    for hit in result.matches {
        let before = if hit.omitted_before { "…" } else { "" };
        let after = if hit.omitted_after { "…" } else { "" };
        writeln!(
            text,
            "文件 {} · 第 {} 行  {before}{}{after}",
            hit.file, hit.line, hit.excerpt
        )
        .expect("writing to String cannot fail");
    }
    Ok(
        json!({"text":text,"matchedLinesLowerBound":matched,"shownLines":shown,"truncated":result.truncated}),
    )
}

#[cfg(target_arch = "wasm32")]
fn read(index: usize, length: usize) -> Result<Vec<u8>, &'static str> {
    zi_resource_input_wasi::read_window(index as i32, length, 0, length)
}

#[cfg(not(target_arch = "wasm32"))]
fn read(index: usize, length: usize) -> std::io::Result<Vec<u8>> {
    let wrong_size = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let path = std::env::args_os().nth(index + 1).ok_or_else(wrong_size)?;
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take((length + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() != length {
        return Err(wrong_size());
    }
    Ok(bytes)
}

fn run() -> Result<Value, Failure> {
    let mut wire = Vec::new();
    std::io::stdin()
        .take((MAX_REQUEST + 1) as u64)
        .read_to_end(&mut wire)
        .map_err(|_| BAD_REQUEST)?;
    if wire.len() > MAX_REQUEST {
        return Err(BAD_REQUEST);
    }
    execute(&wire)
}

fn error((code, message): Failure) -> Value {
    json!({"contractVersion":CONTRACT,"ok":false,"data":null,"error":{"code":code,"message":message}})
}

fn main() {
    let result = match run() {
        Ok(data) => json!({"contractVersion":CONTRACT,"ok":true,"data":data,"error":null}),
        Err(reason) => error(reason),
    };
    let mut bytes = serde_json::to_vec(&result).expect("valid search preview");
    if bytes.len() > MAX_RESULT {
        bytes = serde_json::to_vec(&error(("RESULT_TOO_LARGE", "检索预览超过输出限制。")))
            .expect("fixed result error");
    }
    if std::io::stdout().write_all(&bytes).is_err() {
        std::process::exit(1);
    }
}
