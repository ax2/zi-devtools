use serde::Deserialize;
use serde_json::{Value, json};
#[cfg(not(target_arch = "wasm32"))]
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::io::{Read, Write};
use zi_openapi_draft_wasi::{Error, MAX_BYTES, preview};

const PLUGIN: &str = "com.zicode.devtools.openapi-draft";
const CAPABILITY: &str = "devtools.openapi.request.preview";
const PROFILE: &str = "resource.wasi.input.draft2";
const CONTRACT: &str = "1.0.0-rc.1";
const MAX_REQUEST: usize = 16 * 1024;
const MAX_RESULT: usize = 48 * 1024;
type Failure = (&'static str, &'static str);
const REQUEST: Failure = ("INVALID_REQUEST", "OpenAPI 草稿预览请求无效。");
const RESOURCE: Failure = (
    "INVALID_RESOURCE",
    "请选择并确认一份本机 OpenAPI JSON 文件。",
);
const SIZE: Failure = ("INPUT_TOO_LARGE", "OpenAPI JSON 文件最多 64 KiB。");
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
struct Input {
    method: String,
    path: String,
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
    let request: Request = serde_json::from_slice(wire).map_err(|_| REQUEST)?;
    if request.plugin_id != PLUGIN
        || request.capability_id != CAPABILITY
        || request.scene_id.is_empty()
        || request.scene_id.len() > 128
        || request.command_id.is_some()
        || request.resource_input_profile != PROFILE
        || request.resource_output_profile.is_some()
    {
        return Err(REQUEST);
    }
    let [file] = request.resources.as_slice() else {
        return Err(RESOURCE);
    };
    if file.index != 0 || file.resource_id.is_empty() || file.content_version.len() != 64 {
        return Err(RESOURCE);
    }
    if !matches!(
        file.mime_type.as_str(),
        "application/json" | "text/plain" | "application/octet-stream"
    ) {
        return Err(("UNSUPPORTED_MIME", "请选择 UTF-8 OpenAPI JSON 文件。"));
    }
    if file.byte_length > MAX_BYTES {
        return Err(SIZE);
    }
    let bytes = read(file.byte_length).map_err(|_| READ)?;
    // The production Worker validates the framed content digest before exposing WASI snapshots.
    #[cfg(not(target_arch = "wasm32"))]
    if format!("{:x}", Sha256::digest(&bytes)) != file.content_version {
        return Err(RESOURCE);
    }
    let draft =
        preview(&bytes, &request.input.method, &request.input.path).map_err(
            |error| match error {
                Error::InvalidSelector => (
                    "INVALID_SELECTOR",
                    "请选择 HTTP 方法，路径应为 / 开头的规范相对路径。",
                ),
                Error::TooLarge => SIZE,
                Error::InvalidUtf8 => ("INVALID_UTF8", "OpenAPI 文件必须使用有效的 UTF-8 编码。"),
                Error::InvalidJson => (
                    "INVALID_JSON",
                    "OpenAPI 文件不是有效的严格 JSON，检查重复键、数字与嵌套。",
                ),
                Error::TooComplex => (
                    "SPEC_COMPLEXITY_LIMIT",
                    "规范结构过密或草稿字段过多，请提供较小的规范。",
                ),
                Error::UnsupportedVersion => (
                    "UNSUPPORTED_OPENAPI_VERSION",
                    "仅支持 OpenAPI 3.0 或 3.1 JSON。",
                ),
                Error::InvalidOperation => (
                    "INVALID_OPERATION",
                    "指定接口的参数、认证或请求正文声明无效。",
                ),
                Error::OperationMissing => {
                    ("OPERATION_NOT_FOUND", "在规范中找不到指定的方法与路径。")
                }
                Error::UnsupportedReference => (
                    "UNSUPPORTED_REFERENCE",
                    "当前只支持同文件 parameters 或 requestBodies 组件引用。",
                ),
            },
        )?;
    let auth = if draft.security { "有" } else { "无" };
    let mut text = format!(
        "请求草稿 · {} {}\n认证方案声明：{auth}\n",
        draft.method, draft.path
    );
    let field_count = draft.fields.len();
    for field in draft.fields {
        let required = if field.required { "必填" } else { "可选" };
        let sensitive = if field.sensitive { " · 敏感" } else { "" };
        writeln!(
            text,
            "{} {} · {required}{sensitive}",
            field.location, field.name
        )
        .expect("String write");
    }
    let mut body_types = 0;
    if let Some(body) = draft.body {
        body_types = body.media.len();
        let required = if body.required { "必填" } else { "可选" };
        writeln!(text, "请求正文 · {required} · {}", body.media.join(", ")).expect("String write");
    }
    Ok(
        json!({"text":text,"parameterCount":field_count,"bodyMediaCount":body_types,"securityDeclared":draft.security}),
    )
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
    let mut bytes = serde_json::to_vec(&result).expect("serializable OpenAPI preview");
    if bytes.len() > MAX_RESULT {
        bytes = serde_json::to_vec(&error(("RESULT_TOO_LARGE", "请求草稿超过输出限制。")))
            .expect("fixed error");
    }
    if std::io::stdout().write_all(&bytes).is_err() {
        std::process::exit(1);
    }
}
