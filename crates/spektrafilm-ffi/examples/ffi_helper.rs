//! The helper's stdin/stdout protocol, served through the C ABI instead of
//! `spektrafilm_native::Engine` directly, so the helper's own end-to-end
//! check can drive the FFI unchanged:
//!
//!     cargo build --release -p spektrafilm-ffi --example ffi_helper
//!     scripts/check_native_macos.py --helper target/release/examples/ffi_helper
//!
//! Takes `--data-dir PATH` like the helper.

use spektrafilm_ffi::{negs_engine_call, negs_engine_close, negs_engine_open};
use std::ffi::{CString, c_void};
use std::io::{BufRead, Write};

extern "C" fn emit(context: *mut c_void, json: *const u8, len: usize) {
    let out = unsafe { &mut *(context as *mut std::io::StdoutLock<'static>) };
    let bytes = unsafe { std::slice::from_raw_parts(json, len) };
    // A closed stdout means the app went away; the next read sees EOF.
    let _ = out.write_all(bytes).and_then(|()| out.write_all(b"\n")).and_then(|()| out.flush());
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut data = None;
    while let Some(arg) = args.next() {
        if arg == "--data-dir" {
            data = args.next();
        }
    }
    let data = CString::new(data.unwrap_or_else(|| "data".into())).expect("data dir has no NUL");
    let engine = unsafe { negs_engine_open(data.as_ptr()) };
    assert!(!engine.is_null(), "negs_engine_open failed");
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let context = &mut out as *mut _ as *mut c_void;
        unsafe { negs_engine_call(engine, line.as_ptr(), line.len(), emit, context) };
    }
    unsafe { negs_engine_close(engine) };
}
