use serde::Deserialize;
use serde_json::{Value, json};
#[cfg(not(target_arch = "wasm32"))]
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::io::{Read, Write};
use zi_obsidian_links_wasi::{Error, MAX_BYTES, inventory};

const PLUGIN: &str = "com.zicode.devtools.obsidian-links";
const CAPABILITY: &str = "devtools.obsidian.links.preview";
const PROFILE: &str = "resource.wasi.input.draft2";
const CONTRACT: &str = "1.0.0-rc.1";
const MAX_RESULT: usize = 48 * 1024;
const MAX_REQUEST: usize = 16 * 1024;
type Failure = (&'static str, &'static str);
const REQUEST: Failure = ("INVALID_REQUEST", "双链预览请求无效。");
const RESOURCE: Failure = ("INVALID_RESOURCE", "请选择并确认一份本机 Markdown 文件。");
const SIZE: Failure = ("INPUT_TOO_LARGE", "Markdown 文件最多 32 KiB。");
const READ: Failure = ("RESOURCE_READ_FAILED", "无法读取本次确认的文件。");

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
struct Input {}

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
    let Request {
        plugin_id,
        scene_id,
        capability_id,
        command_id,
        input: Input {},
        resource_input_profile,
        resource_output_profile,
        resources,
    } = serde_json::from_slice(wire).map_err(|_| REQUEST)?;
    if plugin_id != PLUGIN
        || capability_id != CAPABILITY
        || scene_id.is_empty()
        || scene_id.len() > 128
        || command_id.is_some()
        || resource_input_profile != PROFILE
        || resource_output_profile.is_some()
    {
        return Err(REQUEST);
    }
    let [file] = resources.as_slice() else {
        return Err(RESOURCE);
    };
    if file.index != 0 || file.resource_id.is_empty() || file.content_version.len() != 64 {
        return Err(RESOURCE);
    }
    if !matches!(
        file.mime_type.as_str(),
        "text/markdown" | "text/plain" | "application/octet-stream"
    ) {
        return Err(("UNSUPPORTED_MIME", "请选择 UTF-8 Markdown 文件。"));
    }
    if file.byte_length > MAX_BYTES {
        return Err(SIZE);
    }
    let bytes = read(file.byte_length).map_err(|_| READ)?;
    // The production resource Worker verifies the snapshot digest before exposing bytes to WASI.
    #[cfg(not(target_arch = "wasm32"))]
    if format!("{:x}", Sha256::digest(&bytes)) != file.content_version {
        return Err(RESOURCE);
    }
    let report = inventory(&bytes).map_err(|error| match error {
        Error::TooLarge => SIZE,
        Error::MarkdownComplexity => (
            "MARKDOWN_COMPLEXITY_LIMIT",
            "此 Markdown 的代码与格式结构过密，请拆分后分别预览。",
        ),
        Error::InvalidUtf8 => ("INVALID_UTF8", "Markdown 文件必须使用有效的 UTF-8 编码。"),
        Error::ContainsNul => ("CONTAINS_NUL", "Markdown 文件含有空字节。"),
    })?;
    let shown = report.links.len();
    let more = if report.truncated {
        "（还有更多）"
    } else {
        ""
    };
    let mut text = format!("显示 {shown} 条双链{more}。\n");
    for link in report.links {
        let format = if link.embed { "嵌入" } else { "链接" };
        write!(text, "第 {} 行 · {format} · {}", link.line, link.target).expect("String write");
        if let Some(anchor) = link.anchor {
            write!(text, "#{anchor}").expect("String write");
        }
        if let Some(alias) = link.alias {
            write!(text, " | {alias}").expect("String write");
        }
        text.push('\n');
    }
    Ok(json!({"text":text,"shownLinks":shown,"truncated":report.truncated}))
}

#[cfg(target_arch = "wasm32")]
fn read(length: usize) -> Result<Vec<u8>, &'static str> {
    zi_resource_input_wasi::read_window(0, length, 0, length)
}

#[cfg(not(target_arch = "wasm32"))]
fn read(length: usize) -> std::io::Result<Vec<u8>> {
    let invalid = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let path = std::env::args_os().nth(1).ok_or_else(invalid)?;
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take((length + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() != length {
        return Err(invalid());
    }
    Ok(bytes)
}

fn run() -> Result<Value, Failure> {
    let mut wire = Vec::new();
    std::io::stdin()
        .take((MAX_REQUEST + 1) as u64)
        .read_to_end(&mut wire)
        .map_err(|_| REQUEST)?;
    if wire.len() > MAX_REQUEST {
        return Err(REQUEST);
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
    let mut bytes = serde_json::to_vec(&result).expect("serializable inventory");
    if bytes.len() > MAX_RESULT {
        bytes = serde_json::to_vec(&error(("RESULT_TOO_LARGE", "双链预览超过输出限制。")))
            .expect("fixed error");
    }
    if std::io::stdout().write_all(&bytes).is_err() {
        std::process::exit(1);
    }
}
