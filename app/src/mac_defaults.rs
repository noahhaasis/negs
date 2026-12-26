//! The earlier SwiftUI app's user defaults (`dev.negs.app`), as JSON, for
//! `negs_app::mac_import`: strings, numbers, booleans, arrays, dictionaries,
//! and data that holds JSON (the library filter). Dates and archived
//! objects are left out.

use std::ffi::{CStr, CString, c_char};

use objc::runtime::{BOOL, NO, Object};
use objc::{class, msg_send, sel, sel_impl};
use serde_json::{Map, Value};

const DOMAIN: &str = "dev.negs.app";

fn ns_string(text: &str) -> *mut Object {
    let text = CString::new(text).unwrap_or_default();
    unsafe { msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()] }
}

fn is(object: *mut Object, class: &objc::runtime::Class) -> bool {
    let yes: BOOL = unsafe { msg_send![object, isKindOfClass: class] };
    yes != NO
}

fn rust_string(object: *mut Object) -> Option<String> {
    let text: *const c_char = unsafe { msg_send![object, UTF8String] };
    (!text.is_null()).then(|| unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned())
}

fn to_json(object: *mut Object, depth: usize) -> Option<Value> {
    if object.is_null() || depth > 8 {
        return None;
    }
    unsafe {
        if is(object, class!(NSString)) {
            return rust_string(object).map(Value::String);
        }
        if is(object, class!(NSNumber)) {
            let kind: *const c_char = msg_send![object, objCType];
            let kind = if kind.is_null() { "" } else { CStr::from_ptr(kind).to_str().unwrap_or("") };
            return Some(match kind {
                "c" | "B" => {
                    let on: BOOL = msg_send![object, boolValue];
                    Value::Bool(on != NO)
                }
                "f" | "d" => {
                    let number: f64 = msg_send![object, doubleValue];
                    serde_json::Number::from_f64(number).map(Value::Number)?
                }
                _ => {
                    let number: i64 = msg_send![object, longLongValue];
                    Value::from(number)
                }
            });
        }
        if is(object, class!(NSArray)) {
            let count: usize = msg_send![object, count];
            let items = (0..count).filter_map(|i| {
                let item: *mut Object = msg_send![object, objectAtIndex: i];
                to_json(item, depth + 1)
            });
            return Some(Value::Array(items.collect()));
        }
        if is(object, class!(NSDictionary)) {
            let keys: *mut Object = msg_send![object, allKeys];
            let count: usize = msg_send![keys, count];
            let mut map = Map::new();
            for i in 0..count {
                let key: *mut Object = msg_send![keys, objectAtIndex: i];
                if !is(key, class!(NSString)) {
                    continue;
                }
                let value: *mut Object = msg_send![object, objectForKey: key];
                if let (Some(key), Some(value)) = (rust_string(key), to_json(value, depth + 1)) {
                    map.insert(key, value);
                }
            }
            return Some(Value::Object(map));
        }
        if is(object, class!(NSData)) {
            let length: usize = msg_send![object, length];
            let bytes: *const u8 = msg_send![object, bytes];
            if bytes.is_null() || length > 1 << 20 {
                return None;
            }
            return serde_json::from_slice(std::slice::from_raw_parts(bytes, length)).ok();
        }
    }
    None
}

/// The old app's settings under `keys`, or None when it left none.
pub fn read(keys: &[(&str, &str)]) -> Option<Map<String, Value>> {
    unsafe {
        let defaults: *mut Object = msg_send![class!(NSUserDefaults), standardUserDefaults];
        let domain: *mut Object = msg_send![defaults, persistentDomainForName: ns_string(DOMAIN)];
        if domain.is_null() {
            return None;
        }
        let mut map = Map::new();
        for (key, _) in keys {
            let value: *mut Object = msg_send![domain, objectForKey: ns_string(key)];
            if let Some(value) = to_json(value, 0) {
                map.insert((*key).to_string(), value);
            }
        }
        Some(map)
    }
}

/// First preferred language tag from macOS (`NSLocale.preferredLanguages`),
/// for GUI launches from Finder where `LANG` may be unset.
pub fn preferred_language() -> Option<String> {
    unsafe {
        let langs: *mut Object = msg_send![class!(NSLocale), preferredLanguages];
        if langs.is_null() {
            return None;
        }
        let count: usize = msg_send![langs, count];
        if count == 0 {
            return None;
        }
        let first: *mut Object = msg_send![langs, objectAtIndex: 0usize];
        if first.is_null() || !is(first, class!(NSString)) {
            return None;
        }
        rust_string(first)
    }
}
