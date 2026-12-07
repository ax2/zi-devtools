//! Report terminal status and duration from one approved ZiDevTools history snapshot.
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{Read, Write};
use zi_sqlite_browser_wasi::{Failure, open_snapshot, read};

const PLUGIN: &str = "com.zicode.devtools.task-history";
const CAPABILITY: &str = "devtools.task-history.inspect";
const PROFILE: &str = "resource.wasi.input.draft2";
const CONTRACT: &str = "1.0.0-rc.1";
const MAX_INPUT: usize = 128 * 1024;
const MAX_ROWS: usize = 1000;
const REQUEST: Failure = ("INVALID_REQUEST", "任务历史检查请求无效。");
const RESOURCE: Failure = ("INVALID_RESOURCE", "请选择并确认一份静态任务历史文件。");
const HISTORY: Failure = ("INVALID_HISTORY", "请选择 ZiDevTools v1 任务历史静态文件。");
const ROW: Failure = ("INVALID_HISTORY_ROW", "任务历史包含无效的结束状态或耗时。");
const LIMIT: Failure = ("HISTORY_LIMIT", "任务历史超过 1000 条。");

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Request {
    plugin_id: String,
    capability_id: String,
    scene_id: String,
    command_id: Value,
    resource_input_profile: String,
    resource_output_profile: Option<String>,
    resources: Vec<File>,
    input: Input,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct File {
    index: usize,
    resource_id: String,
    content_version: String,
    mime_type: String,
    byte_length: usize,
}

fn summarize(db: &Connection) -> Result<Value, Failure> {
    let version: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|_| HISTORY)?;
    if version != 1 {
        return Err(HISTORY);
    }
    let ordinary: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_list('task_history') WHERE schema='main'
             AND name='task_history' AND type='table' AND ncol=6)",
            [],
            |row| row.get(0),
        )
        .map_err(|_| HISTORY)?;
    if !ordinary {
        return Err(HISTORY);
    }
    let mut statement = db
        .prepare("PRAGMA main.table_xinfo('task_history')")
        .map_err(|_| HISTORY)?;
    let columns = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, u8>(6)?,
            ))
        })
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(|_| HISTORY)?;
    const COLUMNS: [(&str, &str); 6] = [
        ("id", "INTEGER"),
        ("task_key", "TEXT"),
        ("title", "TEXT"),
        ("phase", "TEXT"),
        ("elapsed_ms", "INTEGER"),
        ("completed_at", "INTEGER"),
    ];
    if !columns
        .iter()
        .map(|(name, ty, kind)| (name.as_str(), ty.as_str(), *kind))
        .eq(COLUMNS.into_iter().map(|(name, ty)| (name, ty, 0)))
    {
        return Err(HISTORY);
    }

    let mut statement = db
        .prepare("SELECT phase, elapsed_ms FROM main.task_history LIMIT ?1")
        .map_err(|_| HISTORY)?;
    let mut rows = statement.query([MAX_ROWS + 1]).map_err(|_| HISTORY)?;
    let (mut done, mut failed, mut cancelled) = (0, 0, 0);
    let (mut total, mut longest) = (0_u128, 0_u64);
    while let Some(row) = rows.next().map_err(|_| ROW)? {
        if done + failed + cancelled == MAX_ROWS {
            return Err(LIMIT);
        }
        let phase = row.get_ref(0).map_err(|_| ROW)?.as_str().map_err(|_| ROW)?;
        match phase {
            "done" => done += 1,
            "failed" => failed += 1,
            "cancelled" => cancelled += 1,
            _ => return Err(ROW),
        }
        let elapsed = row.get::<_, u64>(1).map_err(|_| ROW)?;
        total += u128::from(elapsed);
        longest = longest.max(elapsed);
    }

    let count = done + failed + cancelled;
    Ok(json!({
        "schemaVersion": 1,
        "recordCount": count,
        "done": done, "failed": failed, "cancelled": cancelled,
        "totalElapsedMs": total.to_string(),
        "longestElapsedMs": longest.to_string(),
        "text": format!(
            "ZiDevTools 任务历史 v1 · {count} 条\n完成 {done} · 失败 {failed} · 取消 {cancelled}\n累计耗时 {total} ms · 单次最长 {longest} ms"
        )
    }))
}

fn execute(envelope: &[u8]) -> Result<Value, Failure> {
    let request: Request = serde_json::from_slice(envelope).map_err(|_| REQUEST)?;
    if request.plugin_id != PLUGIN
        || request.capability_id != CAPABILITY
        || request.resource_input_profile != PROFILE
        || request.resource_output_profile.is_some()
        || !request.command_id.is_null()
        || request.scene_id.is_empty()
        || request.scene_id.len() > 128
    {
        return Err(REQUEST);
    }
    let Input {} = request.input;
    let [file] = request.resources.as_slice() else {
        return Err(RESOURCE);
    };
    if file.index != 0
        || file.resource_id.is_empty()
        || file.content_version.len() != 64
        || !file
            .content_version
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
        || !matches!(
            file.mime_type.as_str(),
            "application/octet-stream" | "application/x-zicode-sqlite"
        )
    {
        return Err(RESOURCE);
    }
    if file.byte_length > MAX_INPUT {
        return Err(("INPUT_TOO_LARGE", "任务历史文件最多 128 KiB。"));
    }
    let bytes = read(file.byte_length)?;
    summarize(&open_snapshot(&bytes)?)
}

fn main() -> Result<(), std::io::Error> {
    const MAX_ENVELOPE: usize = 16 * 1024;
    let mut envelope = Vec::new();
    let result = std::io::stdin()
        .take((MAX_ENVELOPE + 1) as u64)
        .read_to_end(&mut envelope)
        .map_err(|_| REQUEST)
        .and_then(|length| {
            if length <= MAX_ENVELOPE {
                execute(&envelope)
            } else {
                Err(REQUEST)
            }
        });
    let output = match result {
        Ok(data) => json!({"contractVersion":CONTRACT,"ok":true,"data":data,"error":null}),
        Err((code, message)) => {
            json!({"contractVersion":CONTRACT,"ok":false,"data":null,"error":{"code":code,"message":message}})
        }
    };
    std::io::stdout().write_all(&serde_json::to_vec(&output).expect("bounded response"))
}
