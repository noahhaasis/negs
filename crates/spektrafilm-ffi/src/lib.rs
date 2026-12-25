//! [`spektrafilm_native::Engine`] as a C ABI (`include/spektrafilm_ffi.h`),
//! for apps that can't start the helper process (iOS).

use spektrafilm_native::Engine;
use std::ffi::{CStr, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

pub type Emit = extern "C" fn(context: *mut c_void, json: *const u8, len: usize);

/// # Safety
/// `data_dir` is NULL or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn negs_engine_open(data_dir: *const c_char) -> *mut Engine {
    if data_dir.is_null() {
        return std::ptr::null_mut();
    }
    let Ok(dir) = (unsafe { CStr::from_ptr(data_dir) }).to_str() else {
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(Engine::new(PathBuf::from(dir))))
}

/// # Safety
/// `engine` comes from [`negs_engine_open`] and no other call on it is
/// running; `json` points at `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn negs_engine_call(
    engine: *mut Engine,
    json: *const u8,
    len: usize,
    emit: Emit,
    context: *mut c_void,
) {
    let Some(engine) = (unsafe { engine.as_mut() }) else { return };
    let bytes = if json.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(json, len) } };
    let line = String::from_utf8_lossy(bytes);
    let mut send = |message: &serde_json::Value| {
        let text = message.to_string();
        emit(context, text.as_ptr(), text.len());
    };
    // Engine::handle_line catches the engine's own panics; this keeps any
    // other unwind from crossing into C.
    if catch_unwind(AssertUnwindSafe(|| engine.handle_line(&line, &mut send))).is_err() {
        engine.release_caches();
        send(&serde_json::json!({"id": 0, "error": "The image engine failed. Try a different image or settings."}));
    }
}

/// # Safety
/// `engine` is NULL or comes from [`negs_engine_open`], with no call running.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn negs_engine_release_caches(engine: *mut Engine) {
    if let Some(engine) = unsafe { engine.as_mut() } {
        engine.release_caches();
    }
}

/// # Safety
/// `engine` is NULL or comes from [`negs_engine_open`] and isn't used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn negs_engine_close(engine: *mut Engine) {
    if !engine.is_null() {
        drop(unsafe { Box::from_raw(engine) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn collect(context: *mut c_void, json: *const u8, len: usize) {
        let lines = unsafe { &mut *(context as *mut Vec<String>) };
        lines.push(String::from_utf8(unsafe { std::slice::from_raw_parts(json, len) }.to_vec()).unwrap());
    }

    #[test]
    fn catalog_and_errors_come_back_as_the_helper_writes_them() {
        let data = std::ffi::CString::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data")).unwrap();
        let engine = unsafe { negs_engine_open(data.as_ptr()) };
        assert!(!engine.is_null());
        let mut lines: Vec<String> = Vec::new();
        for request in [r#"{"id":7,"command":"catalog"}"#, r#"{"id":8,"command":"nope"}"#] {
            unsafe {
                negs_engine_call(engine, request.as_ptr(), request.len(), collect, &mut lines as *mut _ as *mut c_void)
            };
        }
        let catalog: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(catalog["id"], 7);
        assert!(catalog["result"]["capabilities"]["export_tiled"].as_bool().unwrap());
        let error: serde_json::Value = serde_json::from_str(&lines[1]).unwrap();
        assert_eq!(error["id"], 8);
        assert!(error["error"].as_str().unwrap().contains("unknown variant"));
        unsafe { negs_engine_release_caches(engine) };
        unsafe { negs_engine_close(engine) };
    }

    /// Replies without their timings, which vary run to run.
    fn untimed(line: &str) -> serde_json::Value {
        fn strip(value: &mut serde_json::Value) {
            match value {
                serde_json::Value::Object(map) => {
                    map.retain(|key, _| !key.ends_with("_ms"));
                    map.values_mut().for_each(strip);
                }
                serde_json::Value::Array(items) => items.iter_mut().for_each(strip),
                _ => {}
            }
        }
        let mut value = serde_json::from_str(line).unwrap();
        strip(&mut value);
        value
    }

    /// The sample RAW through the C ABI and through `Engine` directly, as the
    /// helper serves it: the same replies and the same bytes
    /// in every file the requests write. `scripts/check_native_macos.py
    /// --helper target/release/examples/ffi_helper` covers the rest of the
    /// helper's requests.
    #[test]
    fn sample_raw_matches_the_helper_engine_line_for_line_and_byte_for_byte() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let work = std::env::temp_dir().join(format!("spektrafilm-ffi-test-{}", std::process::id()));
        let mut defaults = serde_json::Value::Null;
        Engine::new(PathBuf::from(format!("{root}/data")))
            .handle_line(r#"{"id":0,"command":"catalog"}"#, &mut |reply| defaults = reply["result"]["defaults"].clone());
        assert!(defaults.is_object());
        let requests = |dir: &std::path::Path| {
            let file = |name: &str| dir.join(name).display().to_string();
            let render = serde_json::json!({
                "id": 1, "command": "render", "input": format!("{root}/web/sample/DSC_2498.dng"),
                "film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": defaults,
                "limit_preview": true, "preview_path": file("preview.rgba"),
            });
            vec![
                render.to_string(),
                serde_json::json!({"id": 2, "command": "save", "render_id": 1, "output": file("saved.tiff")}).to_string(),
                serde_json::json!({"id": 3, "command": "original", "input": render["input"], "params": defaults,
                    "limit_preview": true, "preview_path": file("original.rgba")}).to_string(),
                serde_json::json!({"id": 4, "command": "save", "render_id": 9, "output": file("stale.tiff")}).to_string(),
            ]
        };
        let files = ["preview.rgba", "saved.tiff", "original.rgba"];

        let through_ffi = work.join("ffi");
        std::fs::create_dir_all(&through_ffi).unwrap();
        let data = std::ffi::CString::new(format!("{root}/data")).unwrap();
        let engine = unsafe { negs_engine_open(data.as_ptr()) };
        let mut ffi_lines: Vec<String> = Vec::new();
        for request in requests(&through_ffi) {
            let context = &mut ffi_lines as *mut _ as *mut c_void;
            unsafe { negs_engine_call(engine, request.as_ptr(), request.len(), collect, context) };
        }
        unsafe { negs_engine_close(engine) };

        let direct = work.join("direct");
        std::fs::create_dir_all(&direct).unwrap();
        let mut engine = Engine::new(PathBuf::from(format!("{root}/data")));
        let mut direct_lines: Vec<String> = Vec::new();
        for request in requests(&direct) {
            engine.handle_line(&request, &mut |message| direct_lines.push(message.to_string()));
        }

        let replace = |line: &String, dir: &std::path::Path| line.replace(&dir.display().to_string(), "<work>");
        let ffi: Vec<_> = ffi_lines.iter().map(|line| untimed(&replace(line, &through_ffi))).collect();
        let direct_replies: Vec<_> = direct_lines.iter().map(|line| untimed(&replace(line, &direct))).collect();
        assert_eq!(ffi, direct_replies);
        assert_eq!(ffi.len(), 4, "{ffi:?}");
        assert!(ffi[..3].iter().all(|reply| reply["result"].is_object()), "{ffi:?}");
        assert!(ffi[3]["error"].is_string(), "a stale render id is an error: {:?}", ffi[3]);
        for name in files {
            let (a, b) = (std::fs::read(through_ffi.join(name)).unwrap(), std::fs::read(direct.join(name)).unwrap());
            assert!(!a.is_empty() && a == b, "{name} differs");
        }
        let _ = std::fs::remove_dir_all(&work);
    }
}
