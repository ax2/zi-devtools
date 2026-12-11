//! Read two independently approved table snapshots and publish a new result.
#[cfg(any(test, target_arch = "wasm32"))]
mod merge;

#[cfg(target_arch = "wasm32")]
fn main() -> std::io::Result<()> {
    use merge::{RESOURCE, SETTINGS_BYTES, execute, response};
    use std::io::Read as _;
    let mut wire = Vec::new();
    std::io::stdin()
        .take((SETTINGS_BYTES + 1) as u64)
        .read_to_end(&mut wire)?;
    let result = execute(&wire, |index, size| {
        zi_resource_input_wasi::read_prefix(index as i32, size, size).map_err(|_| RESOURCE)
    })
    .map(|output| {
        // A transport error traps the invocation so the Host cannot publish a partial result.
        bridge::publish([output.csv.as_bytes(), &output.json])
            .expect("publish complete table result");
        output.summary
    });
    serde_json::to_writer(std::io::stdout().lock(), &response(result))?;
    Ok(())
}

#[cfg(target_arch = "wasm32")]
mod bridge {
    #[link(wasm_import_module = "zicode_resource_output_draft1")]
    unsafe extern "C" {
        fn create(mime_index: i32, length: i64) -> i32;
        fn write(index: i32, source: *const u8, length: i32) -> i32;
        fn finish(index: i32) -> i32;
    }

    pub(super) fn publish(outputs: [&[u8]; 2]) -> Result<(), &'static str> {
        const ERROR: &str = "table resource output failed";
        for (index, (mime, bytes)) in [23, 28].into_iter().zip(outputs).enumerate() {
            let index = index as i32;
            if unsafe { create(mime, bytes.len() as i64) } != index {
                return Err(ERROR);
            }
            for chunk in bytes.chunks(64 * 1024) {
                if unsafe { write(index, chunk.as_ptr(), chunk.len() as i32) } != chunk.len() as i32
                {
                    return Err(ERROR);
                }
            }
            if unsafe { finish(index) } != 0 {
                return Err(ERROR);
            }
        }
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("This command runs only inside the Studio WASI Worker.");
}
