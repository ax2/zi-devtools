//! Reads a single confirmed PDF resource and returns embedded text for one page.

use serde::Deserialize;
use serde_json::{Value, json};
use std::io::Read;
use zi_pdf_text_core::{MAX_PDF_BYTES, PageStatus, preview};

const PLUGIN: &str = "com.zicode.devtools.pdf-text";
const CAPABILITY: &str = "devtools.pdf-text.page";
const OUTPUT_PROFILE: &str = "resource.wasi.output.draft1";
type Error = &'static str;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    plugin_id: String,
    scene_id: String,
    capability_id: String,
    command_id: Value,
    input: Input,
    resource_input_profile: String,
    resource_output_profile: Option<String>,
    resources: Vec<Resource>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    page: u32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Resource {
    index: usize,
    resource_id: String,
    content_version: String,
    mime_type: String,
    byte_length: usize,
}

fn execute() -> Result<Value, Error> {
    const ENVELOPE_BYTES: usize = 16 * 1024;
    let mut encoded = Vec::new();
    std::io::stdin()
        .take((ENVELOPE_BYTES + 1) as u64)
        .read_to_end(&mut encoded)
        .map_err(|_| "INVALID_REQUEST")?;
    if encoded.len() > ENVELOPE_BYTES {
        return Err("INVALID_REQUEST");
    }
    let request: Envelope = serde_json::from_slice(&encoded).map_err(|_| "INVALID_REQUEST")?;
    if request.plugin_id != PLUGIN
        || request.scene_id.is_empty()
        || request.capability_id != CAPABILITY
        || !request.command_id.is_null()
        || request.resource_input_profile != "resource.wasi.input.draft2"
        || request.resource_output_profile.as_deref() != Some(OUTPUT_PROFILE)
    {
        return Err("INVALID_REQUEST");
    }
    let [file] = request.resources.as_slice() else {
        return Err("INVALID_RESOURCE");
    };
    if file.index != 0
        || file.resource_id.is_empty()
        || file.content_version.len() != 64
        || !file
            .content_version
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("INVALID_RESOURCE");
    }
    // Studio's generic file picker labels an unknown binary type as octet-stream.
    if file.mime_type != "application/octet-stream" {
        return Err("UNSUPPORTED_MIME");
    }
    if file.byte_length > MAX_PDF_BYTES {
        return Err("INPUT_TOO_LARGE");
    }
    let file = read(file.byte_length)?;
    let page = preview(&file, request.input.page)?;
    let mut result = serde_json::to_value(&page).map_err(|_| "RESULT_FAILED")?;
    if matches!(page.status, PageStatus::Text) && !page.truncated {
        publish(page.content.as_bytes())?;
    }
    result["ok"] = json!(true);
    Ok(result)
}

#[cfg(target_arch = "wasm32")]
fn read(length: usize) -> Result<Vec<u8>, Error> {
    zi_resource_input_wasi::read_prefix(0, length, length)
}

#[cfg(not(target_arch = "wasm32"))]
fn read(length: usize) -> Result<Vec<u8>, Error> {
    // Isolated native counterpart for comparing the same vectors against the real Worker.
    let path = std::env::args_os().nth(1).ok_or("RESOURCE_READ_FAILED")?;
    let file = std::fs::File::open(path).map_err(|_| "RESOURCE_READ_FAILED")?;
    let mut bytes = Vec::new();
    file.take((length + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "RESOURCE_READ_FAILED")?;
    if bytes.len() != length {
        return Err("RESOURCE_READ_FAILED");
    }
    Ok(bytes)
}

#[cfg(target_arch = "wasm32")]
fn publish(bytes: &[u8]) -> Result<(), Error> {
    const TEXT_MIME: i32 = 4;
    #[link(wasm_import_module = "zicode_resource_output_draft1")]
    unsafe extern "C" {
        #[link_name = "create"]
        fn output_create(mime: i32, length: i64) -> i32;
        #[link_name = "write"]
        fn output_write(slot: i32, pointer: *const u8, length: usize) -> i32;
        #[link_name = "finish"]
        fn output_finish(slot: i32) -> i32;
    }
    let slot = unsafe { output_create(TEXT_MIME, bytes.len() as i64) };
    if slot < 0
        || unsafe { output_write(slot, bytes.as_ptr(), bytes.len()) } != bytes.len() as i32
        || unsafe { output_finish(slot) } != 0
    {
        return Err("OUTPUT_WRITE_FAILED");
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn publish(bytes: &[u8]) -> Result<(), Error> {
    use std::io::Write;

    let path = std::env::args_os().nth(2).ok_or("OUTPUT_WRITE_FAILED")?;
    std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|_| "OUTPUT_WRITE_FAILED")
}

fn main() {
    let output = execute().unwrap_or_else(|code| {
        let message = match code {
            "MALFORMED_PDF" => {
                "The PDF or selected page could not be decoded. PDF 或所选页无法解析。"
            }
            "ENCRYPTED_PDF" => "Encrypted PDFs are unsupported. 不支持加密 PDF。",
            "INPUT_TOO_LARGE" => "PDF exceeds 128 KiB. PDF 超过 128 KiB。",
            "PAGE_LIMIT" => "PDF contains more than 32 pages. PDF 超过 32 页。",
            "PAGE_NOT_FOUND" => "Choose a page present in the PDF. 请选择 PDF 中存在的页码。",
            "UNSUPPORTED_MIME" => "Choose a local PDF file. 请选择本机 PDF 文件。",
            "OUTPUT_WRITE_FAILED" => {
                "PDF page text could not be prepared for saving. 无法准备另存 PDF 页文本。"
            }
            _ => "PDF text preview could not be produced. 无法预览 PDF 文本。",
        };
        json!({"ok":false,"error":{"code":code,"message":message}})
    });
    serde_json::to_writer(std::io::stdout().lock(), &output).expect("write result");
}
