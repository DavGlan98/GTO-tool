//! WebAssembly entry points: move request and reply strings between
//! JavaScript and `api.rs`.
//!
//! JavaScript calls `alloc` to get space for the request, writes UTF-8 into
//! it, calls `call(ptr, len)`, then reads `output_len()` bytes from the
//! pointer `call` returned. The request buffer is freed by `call`.
//!
//! `call_binary` works the same way for split solving's binary requests;
//! its reply starts with a status byte: 0 and the result, or 1 and an error
//! message.

use std::cell::RefCell;

use crate::api::Api;

thread_local! {
    static API: RefCell<Api> = RefCell::new(Api::default());
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// # Safety
/// `ptr` must come from `alloc(len)` with `len` initialized bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn call(ptr: *mut u8, len: usize) -> *const u8 {
    let bytes = unsafe { Vec::from_raw_parts(ptr, len, len) };
    let request = String::from_utf8_lossy(&bytes);
    let reply = API.with(|api| api.borrow_mut().handle(&request));
    OUTPUT.with(|out| {
        *out.borrow_mut() = reply.into_bytes();
        out.borrow().as_ptr()
    })
}

/// # Safety
/// As for `call`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn call_binary(ptr: *mut u8, len: usize) -> *const u8 {
    let bytes = unsafe { Vec::from_raw_parts(ptr, len, len) };
    let reply = match API.with(|api| api.borrow_mut().handle_binary(&bytes)) {
        Ok(result) => [vec![0], result].concat(),
        Err(e) => [vec![1], e.into_bytes()].concat(),
    };
    OUTPUT.with(|out| {
        *out.borrow_mut() = reply;
        out.borrow().as_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn output_len() -> usize {
    OUTPUT.with(|out| out.borrow().len())
}
