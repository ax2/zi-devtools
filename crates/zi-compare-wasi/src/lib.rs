//! Bounded proposal and Studio Compare WASI adapters.
//! Four operations reuse the existing adapter in process. No old wire fallback.
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

pub const CONTRACT_VERSION: &str = "1.1.0-proposal.3";
const STUDIO_CONTRACT_VERSION: &str = "1.0.0-rc.1";
pub const REQUEST_LIMIT: usize = 48 * 1024;

/// Diagnostic boundaries; production uses a no-op observer.
#[doc(hidden)]
#[derive(Clone, Copy)]
#[repr(u32)]
pub enum Phase {
    RequestParsed,
    TextParsed,
    TextCompared,
    ResultSerialized,
    TextDiffComputed,
    TextReportFormatted,
    TextInputsValidated,
    TextDirectPrepared,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request<'a> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    contract_version: Option<String>,
    plugin_id: String,
    scene_id: String,
    capability_id: String,
    command_id: (),
    #[serde(borrow)]
    input: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextInput {
    left: String,
    right: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    contract_version: String,
    ok: bool,
    data: Option<Text>,
    error: Option<Error>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Text {
    text: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Error {
    code: String,
    message: String,
}

fn failure(code: &str, message: &str) -> Envelope {
    Envelope {
        contract_version: CONTRACT_VERSION.to_owned(),
        ok: false,
        data: None,
        error: Some(Error {
            code: code.to_owned(),
            message: message.to_owned(),
        }),
    }
}

fn clock_available() -> bool {
    #[cfg(target_os = "wasi")]
    {
        // The generated binding owns the ABI and output pointer. A host must keep
        // this clock available for the whole invocation, not just the preflight.
        unsafe { wasi::clock_time_get(wasi::CLOCKID_MONOTONIC, 1).is_ok() }
    }
    #[cfg(not(target_os = "wasi"))]
    {
        true
    }
}

fn handle(bytes: &[u8], wire_version: &str, observe: &mut impl FnMut(Phase)) -> Envelope {
    if bytes.len() > REQUEST_LIMIT {
        return failure("INPUT_TOO_LARGE", "请求超过 48 KiB");
    }
    if std::str::from_utf8(bytes).is_err() {
        return failure("INVALID_ENCODING", "请求不是有效 UTF-8");
    }
    let Ok(mut request) = serde_json::from_slice::<Request<'_>>(bytes) else {
        return failure("INVALID_INPUT", "请求结构无效");
    };
    // The desktop Worker provides the rc.1 handler envelope without a
    // contractVersion member. The proposal executable requires its explicit ID.
    let request_version = (wire_version != STUDIO_CONTRACT_VERSION).then_some(wire_version);
    if request_version.is_some() && request.contract_version.is_none() {
        return failure("INVALID_INPUT", "请求结构无效");
    }
    observe(Phase::RequestParsed);
    if request.contract_version.as_deref() != request_version
        || request.plugin_id != "com.zicode.devtools.compare"
        || request.scene_id.is_empty()
        || request.scene_id.len() > 128
    {
        return failure("INVALID_INPUT", "协议、插件或场景标识无效");
    }
    if request.capability_id == "devtools.compare.text.diff" {
        let Ok(input) = serde_json::from_str::<TextInput>(request.input.get()) else {
            return failure("INVALID_INPUT", "差异输入结构无效");
        };
        observe(Phase::TextParsed);
        if input.left.len() > 8192 || input.right.len() > 8192 {
            return failure("INPUT_TOO_LARGE", "差异字段超过 UTF-8 字节限制");
        }
        if !clock_available() {
            return failure("RUNTIME_UNAVAILABLE", "运行环境未提供单调时钟");
        }
        let empty = Envelope {
            contract_version: wire_version.to_owned(),
            ok: true,
            data: Some(Text {
                text: String::new(),
            }),
            error: None,
        };
        let overhead = serde_json::to_vec(&empty)
            .expect("empty result serializes")
            .len();
        let result = zi_diff_core::compare_text_budgets_observed(
            &input.left,
            &input.right,
            Some(REQUEST_LIMIT),
            Some(REQUEST_LIMIT.saturating_sub(overhead)),
            |phase| {
                observe(match phase {
                    zi_diff_core::ComparePhase::DiffComputed => Phase::TextDiffComputed,
                    zi_diff_core::ComparePhase::ReportFormatted => Phase::TextReportFormatted,
                    zi_diff_core::ComparePhase::InputsValidated => Phase::TextInputsValidated,
                    zi_diff_core::ComparePhase::DirectPrepared => Phase::TextDirectPrepared,
                })
            },
        );
        observe(Phase::TextCompared);
        return match result {
            Ok(text) => Envelope {
                contract_version: CONTRACT_VERSION.to_owned(),
                ok: true,
                data: Some(Text { text }),
                error: None,
            },
            Err(zi_diff_core::CompareError::ReportTooLarge) => {
                failure("INPUT_TOO_LARGE", "结果超过 48 KiB")
            }
            Err(zi_diff_core::CompareError::InputTooLarge) => {
                failure("INVALID_INPUT", "输入无法按该操作处理")
            }
        };
    }
    // Reuse the complete four-operation implementation as a Rust library.
    // Each binary checks its own wire version before internal normalization.
    request.contract_version = Some(zi_fields_wasi::CONTRACT_VERSION.to_owned());
    let normalized = serde_json::to_vec(&request).expect("request JSON serializes");
    let mut result: Envelope =
        serde_json::from_slice(&zi_fields_wasi::execute_request(&normalized))
            .expect("existing adapter produces JSON");
    result.contract_version = CONTRACT_VERSION.to_owned();
    result
}

/// Bound the final escaped JSON envelope as well as the report itself.
pub fn execute_request(bytes: &[u8]) -> Vec<u8> {
    execute_request_observed(bytes, |_| {})
}

/// Instrumented entry for a separate diagnostic binary, never Host negotiation.
#[doc(hidden)]
pub fn execute_request_observed(bytes: &[u8], mut observe: impl FnMut(Phase)) -> Vec<u8> {
    execute_with_contract(bytes, CONTRACT_VERSION, &mut observe)
}

/// Studio's released Compare contract, with a distinct binary and strict wire ID.
pub fn execute_studio_request(bytes: &[u8]) -> Vec<u8> {
    execute_with_contract(bytes, STUDIO_CONTRACT_VERSION, &mut |_| {})
}

fn execute_with_contract(bytes: &[u8], version: &str, observe: &mut impl FnMut(Phase)) -> Vec<u8> {
    let mut reply = handle(bytes, version, observe);
    reply.contract_version = version.to_owned();
    let output = serde_json::to_vec(&reply).expect("result JSON serializes");
    observe(Phase::ResultSerialized);
    if output.len() <= REQUEST_LIMIT {
        output
    } else {
        let mut reply = failure("INPUT_TOO_LARGE", "结果超过 48 KiB");
        reply.contract_version = version.to_owned();
        serde_json::to_vec(&reply).expect("fixed error serializes")
    }
}

#[cfg(test)]
mod tests;
