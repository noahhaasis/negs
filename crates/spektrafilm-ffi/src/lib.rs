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
}
