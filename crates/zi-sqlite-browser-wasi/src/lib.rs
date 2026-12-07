//! Common read-only SQLite snapshot handling for WASI guests and their fixture adapters.
use rusqlite::{Connection, DatabaseName, ffi, serialize::OwnedData};
#[cfg(not(target_arch = "wasm32"))]
use std::io::Read as _;
use std::ptr::NonNull;

pub type Failure = (&'static str, &'static str);
pub const DATABASE: Failure = ("INVALID_DATABASE", "无法以只读方式读取此 SQLite 文件。");
const READ: Failure = ("RESOURCE_READ_FAILED", "无法读取已确认的 SQLite 文件。");

pub fn open_snapshot(bytes: &[u8]) -> Result<Connection, Failure> {
    if bytes.len() < 512 || !bytes.starts_with(b"SQLite format 3\0") {
        return Err(DATABASE);
    }
    if bytes[18] == 2 || bytes[19] == 2 {
        return Err((
            "WAL_SNAPSHOT",
            "请选择完整的 SQLite 独立副本。当前文件依赖 WAL 或其他辅助文件。",
        ));
    }
    if bytes[18] != 1 || bytes[19] != 1 {
        return Err(DATABASE);
    }
    let encoded_size = u16::from_be_bytes([bytes[16], bytes[17]]);
    let page_size = if encoded_size == 1 {
        65_536
    } else {
        usize::from(encoded_size)
    };
    if !(512..=65_536).contains(&page_size)
        || !page_size.is_power_of_two()
        || !bytes.len().is_multiple_of(page_size)
    {
        return Err(DATABASE);
    }
    let encoding = u32::from_be_bytes([bytes[56], bytes[57], bytes[58], bytes[59]]);
    if !matches!(encoding, 0 | 1) {
        return Err((
            "UNSUPPORTED_ENCODING",
            "请选择使用 UTF-8 编码的 SQLite 数据库。",
        ));
    }
    let declared_pages = u32::from_be_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]);
    if bytes[24..28] == bytes[92..96]
        && declared_pages != 0
        && declared_pages as usize != bytes.len() / page_size
    {
        return Err(DATABASE);
    }
    let mut connection = Connection::open_in_memory().map_err(|_| DATABASE)?;
    connection
        .pragma_update(None, "trusted_schema", false)
        .map_err(|_| DATABASE)?;
    let pointer = NonNull::new(unsafe { ffi::sqlite3_malloc64(bytes.len() as u64) }.cast::<u8>())
        .ok_or(DATABASE)?;
    // SQLite owns the copied allocation. The original snapshot remains read-only.
    let owned = unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.as_ptr(), bytes.len());
        OwnedData::from_raw_nonnull(pointer, bytes.len())
    };
    connection
        .deserialize(DatabaseName::Main, owned, true)
        .map_err(|_| DATABASE)?;
    connection
        .pragma_update(None, "query_only", true)
        .map_err(|_| DATABASE)?;
    Ok(connection)
}

#[cfg(target_arch = "wasm32")]
pub fn read(length: usize) -> Result<Vec<u8>, Failure> {
    zi_resource_input_wasi::read_window(0, length, 0, length).map_err(|_| READ)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn read(length: usize) -> Result<Vec<u8>, Failure> {
    let path = std::env::args_os().nth(1).ok_or(READ)?;
    let source = std::fs::File::open(path).map_err(|_| READ)?;
    let mut bytes = Vec::new();
    source
        .take((length + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| READ)?;
    if bytes.len() != length {
        return Err(READ);
    }
    Ok(bytes)
}
