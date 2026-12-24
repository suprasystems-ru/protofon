#![no_std]
#![allow(non_snake_case, dead_code)]
use core::ffi::c_void;
#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn GetProcessHeap() -> *mut c_void;
    fn HeapAlloc(h: *mut c_void, flags: u32, bytes: usize) -> *mut c_void;
    fn HeapFree(h: *mut c_void, flags: u32, p: *mut c_void) -> i32;
}
#[no_mangle] pub static __security_cookie: usize = 0x2B992DDFA232;
#[no_mangle] pub static __security_cookie_complement: usize = !0x2B992DDFA232usize;
#[no_mangle] pub extern "C" fn __security_check_cookie(_x: usize) {}
#[no_mangle] pub extern "C" fn __report_gsfailure(_x: usize) -> ! { loop {} }
// CFG dispatch: indirect call target is in RAX — jump to it.
#[no_mangle] pub unsafe extern "C" fn __guard_dispatch_icall() { core::arch::asm!("jmp rax", options(noreturn)); }
#[no_mangle] pub static __guard_dispatch_icall_fptr: unsafe extern "C" fn() = __guard_dispatch_icall;
#[no_mangle] pub static mut _Init_thread_epoch: u32 = 0;
#[no_mangle] pub unsafe extern "C" fn _Init_thread_header(p: *mut i32) { *p = 2; }
#[no_mangle] pub unsafe extern "C" fn _Init_thread_footer(p: *mut i32) { *p = 2; _Init_thread_epoch += 1; }

unsafe fn alloc(n: usize) -> *mut c_void { HeapAlloc(GetProcessHeap(), 0, if n == 0 { 1 } else { n }) }
#[export_name = "??2@YAPEAX_K@Z"] pub unsafe extern "C" fn op_new(n: usize) -> *mut c_void { alloc(n) }
#[export_name = "??2@YAPEAX_KAEBUnothrow_t@std@@@Z"] pub unsafe extern "C" fn op_new_nt(n: usize, _t: *const c_void) -> *mut c_void { alloc(n) }
#[export_name = "??3@YAXPEAX@Z"] pub unsafe extern "C" fn op_del(p: *mut c_void) { if !p.is_null() { HeapFree(GetProcessHeap(), 0, p); } }
#[export_name = "??3@YAXPEAX_K@Z"] pub unsafe extern "C" fn op_del_sz(p: *mut c_void, _n: usize) { if !p.is_null() { HeapFree(GetProcessHeap(), 0, p); } }
#[export_name = "?nothrow@std@@3Unothrow_t@1@B"] pub static NOTHROW: u64 = 0;