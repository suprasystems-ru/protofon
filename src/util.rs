//! РЈС‚РёР»РёС‚С‹: РІСЂРµРјСЏ, С„РѕСЂРјР°С‚РёСЂРѕРІР°РЅРёРµ, WAV.
use std::time::{SystemTime as StdSystemTime, UNIX_EPOCH};

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct SystemTime {
    year: u16, month: u16, dow: u16, day: u16, hour: u16, minute: u16, second: u16, ms: u16,
}

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn GetLocalTime(t: *mut SystemTime);
    fn GetSystemTime(t: *mut SystemTime);
}

pub fn now_unix() -> u64 {
    StdSystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// РЎРјРµС‰РµРЅРёРµ Р»РѕРєР°Р»СЊРЅРѕРіРѕ РІСЂРµРјРµРЅРё РѕС‚ UTC РІ РјРёРЅСѓС‚Р°С… (С‡РµСЂРµР· GetLocalTime/GetSystemTime).
pub fn local_offset_minutes() -> i64 {
    unsafe {
        let mut l = SystemTime::default();
        let mut u = SystemTime::default();
        GetLocalTime(&mut l);
        GetSystemTime(&mut u);
        let ls = days_from_civil(l.year as i64, l.month as u32, l.day as u32) * 86400 + l.hour as i64 * 3600 + l.minute as i64 * 60 + l.second as i64;
        let us = days_from_civil(u.year as i64, u.month as u32, u.day as u32) * 86400 + u.hour as i64 * 3600 + u.minute as i64 * 60 + u.second as i64;
        (ls - us) / 60
    }
}

/// Р”РЅРё РѕС‚ 1970-01-01 РґР»СЏ РґР°С‚С‹ (РѕР±СЂР°С‚РЅС‹Р№ Рє civil_from_days).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe as i64 - 719468
}

/// Р¤РѕСЂРјР°С‚РёСЂСѓРµС‚ unix-РІСЂРµРјСЏ РєР°Рє ISO-8601 РІ Р»РѕРєР°Р»СЊРЅРѕРј РІСЂРµРјРµРЅРё.
pub fn iso_from_unix(secs: u64, offset_min: i64) -> String {
    let local = secs as i64 + offset_min * 60;
    let days = local.div_euclid(86400);
    let rem = local.rem_euclid(86400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (y, mo, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", y, mo, d, h, m, s)
}

pub fn now_iso() -> String {
    iso_from_unix(now_unix(), local_offset_minutes())
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

pub fn fmt_hms(ms: u64) -> String {
    let total = ms / 1000;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 { format!("{:02}:{:02}:{:02}", h, m, s) } else { format!("{:02}:{:02}", m, s) }
}

/// Р—Р°РїРёСЃС‹РІР°РµС‚ mono 16 РєР“С† PCM16 WAV (РґР»СЏ РїРµСЂРµРґР°С‡Рё РІ STT-РґРІРёР¶РєРё).
pub fn write_wav(path: &std::path::Path, samples: &[f32], sample_rate: u32) -> std::io::Result<()> {
    use std::io::Write;
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    let mut f = std::fs::File::create(path)?;
    f.write_all(&out)
}

#[repr(C)]
struct ProcessEntry32W {
    dw_size: u32,
    cnt_usage: u32,
    th32_process_id: u32,
    th32_default_heap_id: usize,
    th32_module_id: u32,
    cnt_threads: u32,
    th32_parent_process_id: u32,
    pc_pri_class_base: i32,
    dw_flags: u32,
    sz_exe_file: [u16; 260],
}

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut core::ffi::c_void;
    fn Process32FirstW(snap: *mut core::ffi::c_void, pe: *mut ProcessEntry32W) -> i32;
    fn Process32NextW(snap: *mut core::ffi::c_void, pe: *mut ProcessEntry32W) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut core::ffi::c_void;
    fn QueryFullProcessImageNameW(h: *mut core::ffi::c_void, flags: u32, buf: *mut u16, size: *mut u32) -> i32;
    fn TerminateProcess(h: *mut core::ffi::c_void, code: u32) -> i32;
    fn CloseHandle(h: *mut core::ffi::c_void) -> i32;
    fn GetCurrentProcessId() -> u32;
}

/// Завершает процессы, чей исполняемый файл совпадает с target (например, наши дочерние llama-server/sherpa).
/// Чужие серверы (LM Studio, cognee) не затрагиваются: сравнение идёт по полному пути образа.
pub fn kill_processes_by_image(target: &std::path::Path) -> usize {
    if !target.exists() { return 0; }
    let target_norm = target.to_string_lossy().replace('/', "\\").to_lowercase();
    let target_name = target.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    if target_norm.is_empty() || target_name.is_empty() { return 0; }
    let mut killed = 0usize;
    unsafe {
        let snap = CreateToolhelp32Snapshot(0x2, 0);
        if snap.is_null() || snap == (-1isize) as *mut core::ffi::c_void { return 0; }
        let mut pe: ProcessEntry32W = std::mem::zeroed();
        pe.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
        let me = GetCurrentProcessId();
        let mut ok = Process32FirstW(snap, &mut pe) != 0;
        while ok {
            let pid = pe.th32_process_id;
            let name_end = pe.sz_exe_file.iter().position(|&c| c == 0).unwrap_or(pe.sz_exe_file.len());
            let name = String::from_utf16_lossy(&pe.sz_exe_file[..name_end]).to_lowercase();
            if pid != 0 && pid != me && name == target_name {
                let h = OpenProcess(0x0001 | 0x1000, 0, pid);
                if !h.is_null() {
                    let mut buf = [0u16; 1024];
                    let mut len = buf.len() as u32;
                    if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0 {
                        let full = String::from_utf16_lossy(&buf[..len as usize]).replace('/', "\\").to_lowercase();
                        if full == target_norm {
                            if TerminateProcess(h, 1) != 0 { killed += 1; }
                        }
                    }
                    CloseHandle(h);
                }
            }
            pe.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
            ok = Process32NextW(snap, &mut pe) != 0;
        }
        CloseHandle(snap);
    }
    killed
}
