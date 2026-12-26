//! Audio Ingestion: захват через WASAPI (микрофон и системный звук/loopback),
//! ресемплинг в 16 кГц mono на лету и кольцевой буфер скользящего окна.
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const TARGET_RATE: u32 = 16_000;

/// Кольцевой буфер 16 кГц mono: хранит только последние `capacity` семплов,
/// старые вытесняются немедленно (бесконечные сессии без роста RAM).
pub struct RingBuffer {
    buf: VecDeque<f32>,
    capacity: usize,
    total: u64,
}

impl RingBuffer {
    pub fn new(capacity: usize) -> RingBuffer {
        RingBuffer { buf: VecDeque::with_capacity(capacity.min(1 << 20)), capacity, total: 0 }
    }
    pub fn push_slice(&mut self, s: &[f32]) {
        for &v in s {
            if self.buf.len() == self.capacity { self.buf.pop_front(); }
            self.buf.push_back(v);
            self.total += 1;
        }
    }
    pub fn snapshot(&self) -> Vec<f32> { self.buf.iter().copied().collect() }
    pub fn len(&self) -> usize { self.buf.len() }
    pub fn capacity(&self) -> usize { self.capacity }
    pub fn total(&self) -> u64 { self.total }
    pub fn clear(&mut self) { self.buf.clear(); self.total = 0; }
}

/// Потокобезопасный приёмник: кольцо аудио + счётчики RMS.
pub struct AudioSink {
    pub ring: Mutex<RingBuffer>,
    pub rms: Mutex<f32>,
    pub peak: Mutex<f32>,
    pub frames: AtomicU64,
    pub last_error: Mutex<String>,
    record: Mutex<Option<WavRecorder>>,
}

struct WavRecorder { file: File, data_bytes: u32 }

impl AudioSink {
    pub fn new(capacity: usize) -> AudioSink {
        AudioSink { ring: Mutex::new(RingBuffer::new(capacity)), rms: Mutex::new(0.0), peak: Mutex::new(0.0), frames: AtomicU64::new(0), last_error: Mutex::new(String::new()), record: Mutex::new(None) }
    }
    pub fn push(&self, samples: &[f32]) {
        if samples.is_empty() { return; }
        let mut ring = self.ring.lock().unwrap();
        ring.push_slice(samples);
        let mut sum = 0.0f64;
        let mut pk = 0.0f32;
        for &s in samples { sum += (s * s) as f64; pk = pk.max(s.abs()); }
        *self.rms.lock().unwrap() = (sum / samples.len() as f64).sqrt() as f32;
        *self.peak.lock().unwrap() = pk;
        self.frames.fetch_add(samples.len() as u64, Ordering::Relaxed);
        if let Ok(mut rec) = self.record.lock() {
            if let Some(r) = rec.as_mut() {
                let mut bytes = Vec::with_capacity(samples.len() * 2);
                for &s in samples { bytes.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()); }
                let _ = r.file.write_all(&bytes);
                r.data_bytes = r.data_bytes.saturating_add(bytes.len() as u32);
            }
        }
    }
    pub fn rms(&self) -> f32 { *self.rms.lock().unwrap() }
    pub fn peak(&self) -> f32 { *self.peak.lock().unwrap() }
    pub fn set_error(&self, e: String) { *self.last_error.lock().unwrap() = e; }
    pub fn error_text(&self) -> String { self.last_error.lock().unwrap().clone() }

    /// Пишет весь входящий поток в WAV (16 kHz mono PCM) для диаризации.
    pub fn start_record(&self, path: &Path) -> Result<(), String> {
        let _ = self.stop_record();
        if let Some(p) = path.parent() { std::fs::create_dir_all(p).map_err(|e| e.to_string())?; }
        let mut file = File::create(path).map_err(|e| e.to_string())?;
        write_wav_header(&mut file, 0)?;
        *self.record.lock().unwrap() = Some(WavRecorder { file, data_bytes: 0 });
        Ok(())
    }

    pub fn stop_record(&self) -> Result<(), String> {
        let mut guard = self.record.lock().unwrap();
        if let Some(mut r) = guard.take() {
            let data = r.data_bytes;
            r.file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
            write_wav_header(&mut r.file, data)?;
            r.file.flush().ok();
        }
        Ok(())
    }
}

fn write_wav_header(file: &mut File, data_bytes: u32) -> Result<(), String> {
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36u32.saturating_add(data_bytes)).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&TARGET_RATE.to_le_bytes());
    h.extend_from_slice(&(TARGET_RATE * 2).to_le_bytes());
    h.extend_from_slice(&2u16.to_le_bytes());
    h.extend_from_slice(&16u16.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data_bytes.to_le_bytes());
    file.write_all(&h).map_err(|e| e.to_string())
}

pub struct CaptureHandle {
    pub stop: Arc<AtomicBool>,
    pub threads: Vec<std::thread::JoinHandle<()>>,
}

/// Простой линейный ресемплер произвольной частоты -> 16 кГц (моно).
pub struct Resampler {
    in_rate: u32,
    pos: f64,
    prev: f32,
    ratio: f64,
}

impl Resampler {
    pub fn new(in_rate: u32) -> Resampler {
        Resampler { in_rate, pos: 0.0, prev: 0.0, ratio: in_rate as f64 / TARGET_RATE as f64 }
    }
    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        if self.in_rate == TARGET_RATE { return input.to_vec(); }
        let mut out = Vec::with_capacity((input.len() as f64 / self.ratio).ceil() as usize + 2);
        let mut i = 0usize;
        let step = self.ratio;
        // Проход с линейной интерполяцией; позиция «дробится» между вызовами.
        let mut pos = self.pos;
        let n = input.len();
        while pos < n as f64 {
            let idx = pos.floor() as usize;
            let frac = (pos - idx as f64) as f32;
            let a = if idx == 0 { self.prev } else { input[idx - 1] };
            let b = input.get(idx).copied().unwrap_or(a);
            out.push(a + (b - a) * frac);
            pos += step;
            i += 1;
            if i > 2_000_000 { break; }
        }
        self.pos = pos - n as f64;
        if self.pos < 0.0 { self.pos = 0.0; }
        self.prev = *input.last().unwrap_or(&self.prev);
        out
    }
}

// ===== WASAPI (raw-dylib, ручные COM-виртуальные таблицы) =====

#[repr(C)] #[derive(Clone, Copy)] pub struct Guid { pub data1: u32, pub data2: u16, pub data3: u16, pub data4: [u8; 8] }

pub const CLSID_MMDEVICE_ENUMERATOR: Guid = Guid { data1: 0xBCDE0395, data2: 0xE52F, data3: 0x467C, data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E] };
pub const IID_IMMDEVICE_ENUMERATOR: Guid = Guid { data1: 0xA95664D2, data2: 0x9614, data3: 0x4F35, data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6] };
pub const IID_IAUDIO_CLIENT: Guid = Guid { data1: 0x1CB9AD4C, data2: 0xDBFA, data3: 0x4C32, data4: [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2] };
pub const IID_IAUDIO_CAPTURE_CLIENT: Guid = Guid { data1: 0xC8ADBD64, data2: 0xE71E, data3: 0x48A0, data4: [0xA4, 0xDE, 0x18, 0x5C, 0x39, 0x5C, 0xD3, 0x17] };

#[repr(C)] pub struct WaveFormat { pub format_tag: u16, pub channels: u16, pub samples_per_sec: u32, pub avg_bytes_per_sec: u32, pub block_align: u16, pub bits_per_sample: u16, pub cb_size: u16 }
#[repr(C)] pub struct WaveFormatExtensible { pub wf: WaveFormat, pub valid_bits: u16, pub channel_mask: u32, pub sub_format: Guid }

#[repr(C)] pub struct PropertyKey { pub fmtid: Guid, pub pid: u32 }

#[link(name = "ole32", kind = "raw-dylib")]
extern "system" {
    fn CoInitializeEx(pv: *mut core::ffi::c_void, coinit: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(rclsid: *const Guid, outer: *mut core::ffi::c_void, clsctx: u32, riid: *const Guid, ppv: *mut *mut core::ffi::c_void) -> i32;
    fn CoTaskMemFree(pv: *mut core::ffi::c_void);
}
#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn OpenThread(dwDesiredAccess: u32, bInheritHandle: i32, dwThreadId: u32) -> *mut core::ffi::c_void;
    fn GetThreadPriority(hThread: *mut core::ffi::c_void) -> i32;
    fn SetThreadPriority(hThread: *mut core::ffi::c_void, nPriority: i32) -> i32;
    fn CloseHandle(h: *mut core::ffi::c_void) -> i32;
}

const CLSCTX_ALL: u32 = 23;
const COINIT_MULTITHREADED: u32 = 0x0;
const THREAD_PRIORITY_TIME_CRITICAL: i32 = 15;
const THREAD_PRIORITY_NORMAL: i32 = 0;
const RPC_E_CHANGED_MODE: i32 = 0x80010106u32 as i32;
const AUDCLNT_STREAMFLAGS_LOOPBACK: u32 = 0x0002_0000;
const AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM: u32 = 0x8000_0000;
const AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY: u32 = 0x0800_0000;
const AUDCLNT_SHAREMODE_SHARED: i32 = 0;
const E_RENDER: i32 = 0;
const E_CAPTURE: i32 = 1;
const E_ALL: i32 = 2;

type VT = *const *const core::ffi::c_void;

unsafe fn vt_call0(obj: *mut core::ffi::c_void, slot: usize) -> isize {
    let v = *(obj as *mut VT);
    let f: extern "system" fn(*mut core::ffi::c_void) -> isize = std::mem::transmute(*v.add(slot));
    f(obj)
}
unsafe fn vt_call1_p(obj: *mut core::ffi::c_void, slot: usize, a: *mut core::ffi::c_void) -> isize {
    let v = *(obj as *mut VT);
    let f: extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> isize = std::mem::transmute(*v.add(slot));
    f(obj, a)
}

pub struct DeviceInfo { pub id: String, pub name: String }

#[repr(C)]
struct PropVariant { vt: u16, r1: u16, r2: u16, r3: u16, data: [u64; 2] }

const IID_IMMDEVICE_OPEN: u32 = 4;
const PKEY_FRIENDLY_NAME: PropertyKey = PropertyKey { fmtid: Guid { data1: 0xA45C254E, data2: 0xDF1C, data3: 0x4EFD, data4: [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0] }, pid: 14 };
const DEVICE_STATE_ACTIVE: u32 = 1;
const STGM_READ: u32 = 0;

/// Перечисление активных устройств через IMMDeviceEnumerator. direction: 0 — вывод, 1 — ввод.
pub unsafe fn enumerate_devices(direction: i32) -> Vec<DeviceInfo> {
    let fallback_name = if direction == 0 { "Системный звук (по умолчанию)" } else { "Микрофон (по умолчанию)" };
    let fallback = vec![DeviceInfo { id: String::new(), name: fallback_name.to_string() }];
    let hr = CoInitializeEx(std::ptr::null_mut(), COINIT_MULTITHREADED);
    let co_ok = hr >= 0 || hr == RPC_E_CHANGED_MODE;
    let result = (|| -> Vec<DeviceInfo> {
        let mut enum_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(&CLSID_MMDEVICE_ENUMERATOR, std::ptr::null_mut(), CLSCTX_ALL, &IID_IMMDEVICE_ENUMERATOR, &mut enum_ptr);
        if hr < 0 || enum_ptr.is_null() { return Vec::new(); }
        let flow = if direction == 0 { 0u32 } else { 1u32 };
        let enum_eps: extern "system" fn(*mut core::ffi::c_void, u32, u32, *mut *mut core::ffi::c_void) -> isize = { let v = *(enum_ptr as *mut VT); std::mem::transmute(*v.add(3)) };
        let mut coll: *mut core::ffi::c_void = std::ptr::null_mut();
        let hr = enum_eps(enum_ptr, flow, DEVICE_STATE_ACTIVE, &mut coll);
        if hr < 0 || coll.is_null() { return Vec::new(); }
        // Идентификатор устройства по умолчанию, чтобы пометить его в списке.
        let get_default: extern "system" fn(*mut core::ffi::c_void, u32, i32, *mut *mut core::ffi::c_void) -> isize = { let v = *(enum_ptr as *mut VT); std::mem::transmute(*v.add(4)) };
        let mut def_dev: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut default_id = String::new();
        if get_default(enum_ptr, flow, E_ALL, &mut def_dev) >= 0 && !def_dev.is_null() {
            let get_id: extern "system" fn(*mut core::ffi::c_void, *mut *mut u16) -> isize = { let v = *(def_dev as *mut VT); std::mem::transmute(*v.add(5)) };
            let mut p: *mut u16 = std::ptr::null_mut();
            if get_id(def_dev, &mut p) >= 0 && !p.is_null() { default_id = pwstr_to_string(p); CoTaskMemFree(p as *mut core::ffi::c_void); }
            let release: extern "system" fn(*mut core::ffi::c_void) -> u32 = { let v = *(def_dev as *mut VT); std::mem::transmute(*v.add(2)) };
            release(def_dev);
        }
        let get_count: extern "system" fn(*mut core::ffi::c_void, *mut u32) -> isize = { let v = *(coll as *mut VT); std::mem::transmute(*v.add(3)) };
        let item: extern "system" fn(*mut core::ffi::c_void, u32, *mut *mut core::ffi::c_void) -> isize = { let v = *(coll as *mut VT); std::mem::transmute(*v.add(4)) };
        let mut count = 0u32;
        let _ = get_count(coll, &mut count);
        let mut out = Vec::new();
        for i in 0..count.min(64) {
            let mut dev: *mut core::ffi::c_void = std::ptr::null_mut();
            if item(coll, i, &mut dev) < 0 || dev.is_null() { continue; }
            let get_id: extern "system" fn(*mut core::ffi::c_void, *mut *mut u16) -> isize = { let v = *(dev as *mut VT); std::mem::transmute(*v.add(5)) };
            let mut id_ptr: *mut u16 = std::ptr::null_mut();
            let mut id = String::new();
            if get_id(dev, &mut id_ptr) >= 0 && !id_ptr.is_null() { id = pwstr_to_string(id_ptr); CoTaskMemFree(id_ptr as *mut core::ffi::c_void); }
            if id.is_empty() { let release: extern "system" fn(*mut core::ffi::c_void) -> u32 = { let v = *(dev as *mut VT); std::mem::transmute(*v.add(2)) }; release(dev); continue; }
            let mut name = String::new();
            let open_store: extern "system" fn(*mut core::ffi::c_void, u32, *mut *mut core::ffi::c_void) -> isize = { let v = *(dev as *mut VT); std::mem::transmute(*v.add(4)) };
            let mut store: *mut core::ffi::c_void = std::ptr::null_mut();
            if open_store(dev, STGM_READ, &mut store) >= 0 && !store.is_null() {
                let get_value: extern "system" fn(*mut core::ffi::c_void, *const PropertyKey, *mut PropVariant) -> isize = { let v = *(store as *mut VT); std::mem::transmute(*v.add(5)) };
                let mut pv = PropVariant { vt: 0, r1: 0, r2: 0, r3: 0, data: [0, 0] };
                if get_value(store, &PKEY_FRIENDLY_NAME, &mut pv) >= 0 && pv.vt == 31 {
                    let p = pv.data[0] as *mut u16;
                    if !p.is_null() { name = pwstr_to_string(p); CoTaskMemFree(p as *mut core::ffi::c_void); }
                }
                let release_store: extern "system" fn(*mut core::ffi::c_void) -> u32 = { let v = *(store as *mut VT); std::mem::transmute(*v.add(2)) };
                release_store(store);
            }
            if name.is_empty() { name = format!("Аудиоустройство {}", i + 1); }
            if id == default_id { name.push_str(" (по умолчанию)"); }
            let release: extern "system" fn(*mut core::ffi::c_void) -> u32 = { let v = *(dev as *mut VT); std::mem::transmute(*v.add(2)) };
            release(dev);
            out.push(DeviceInfo { id, name });
        }
        let release_coll: extern "system" fn(*mut core::ffi::c_void) -> u32 = { let v = *(coll as *mut VT); std::mem::transmute(*v.add(2)) };
        release_coll(coll);
        let release_enum: extern "system" fn(*mut core::ffi::c_void) -> u32 = { let v = *(enum_ptr as *mut VT); std::mem::transmute(*v.add(2)) };
        release_enum(enum_ptr);
        out
    })();
    if co_ok { CoUninitialize(); }
    if result.is_empty() { fallback } else { result }
}

unsafe fn pwstr_to_string(p: *mut u16) -> String {
    let mut len = 0usize; while *p.add(len) != 0 { len += 1; }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

unsafe fn activate_endpoint(enum_ptr: *mut core::ffi::c_void, direction: i32, device_id: &str) -> Result<*mut core::ffi::c_void, String> {
    let mut id_w: Vec<u16> = device_id.encode_utf16().collect(); id_w.push(0);
    let mut dev: *mut core::ffi::c_void = std::ptr::null_mut();
    if device_id.is_empty() {
        let get_default: extern "system" fn(*mut core::ffi::c_void, u32, i32, *mut *mut core::ffi::c_void) -> isize = { let v = *(enum_ptr as *mut VT); std::mem::transmute(*v.add(4)) };
        let flow = if direction == 0 { 0u32 } else { 1u32 };
        let hr = get_default(enum_ptr, flow, E_ALL, &mut dev);
        if hr < 0 { return Err(format!("Не удалось получить устройство по умолчанию (hr=0x{hr:08X})")); }
    } else {
        let get_by_id: extern "system" fn(*mut core::ffi::c_void, *const u16, *mut *mut core::ffi::c_void) -> isize = { let v = *(enum_ptr as *mut VT); std::mem::transmute(*v.add(5)) };
        let hr = get_by_id(enum_ptr, id_w.as_ptr(), &mut dev);
        if hr < 0 { return Err(format!("Устройство не найдено (hr=0x{hr:08X})")); }
    }
    let mut client: *mut core::ffi::c_void = std::ptr::null_mut();
    // IMMDevice::Activate(slot 3)
    let activate: extern "system" fn(*mut core::ffi::c_void, *const Guid, u32, *mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> isize = { let v = *(dev as *mut VT); std::mem::transmute(*v.add(3)) };
    let hr = activate(dev, &IID_IAUDIO_CLIENT, CLSCTX_ALL, std::ptr::null_mut(), &mut client);
    if hr < 0 || client.is_null() { return Err(format!("Не удалось активировать IAudioClient (hr=0x{hr:08X})")); }
    Ok(client)
}

/// Запуск захвата. Возвращает handle; аудио 16k mono складывается в sink.
pub fn start(source: &str, input_device: &str, sink: Arc<AudioSink>) -> Result<CaptureHandle, String> {
    let want_mic = source == "mic" || source == "both";
    let want_loop = source == "loopback" || source == "both";
    let stop = Arc::new(AtomicBool::new(false));
    let mut threads = Vec::new();
    if want_mic {
        let sink = sink.clone();
        let dev = input_device.to_string();
        let stop_c = stop.clone();
        let sink_err = sink.clone();
        threads.push(std::thread::spawn(move || { if let Err(e) = capture_thread(1, &dev, sink, stop_c, false) { sink_err.set_error(format!("mic: {e}")); } }));
    }
    if want_loop {
        let sink = sink.clone();
        let stop_c = stop.clone();
        let sink_err = sink.clone();
        threads.push(std::thread::spawn(move || { if let Err(e) = capture_thread(0, "", sink, stop_c, true) { sink_err.set_error(format!("loopback: {e}")); } }));
    }
    if threads.is_empty() { return Err("Источник аудио не выбран".into()); }
    Ok(CaptureHandle { stop, threads })
}

fn capture_thread(direction: i32, device_id: &str, sink: Arc<AudioSink>, stop: Arc<AtomicBool>, loopback: bool) -> Result<(), String> {
    unsafe {
        let hr = CoInitializeEx(std::ptr::null_mut(), COINIT_MULTITHREADED);
        let co_ok = hr >= 0 || hr == RPC_E_CHANGED_MODE;
        let mut enum_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(&CLSID_MMDEVICE_ENUMERATOR, std::ptr::null_mut(), CLSCTX_ALL, &IID_IMMDEVICE_ENUMERATOR, &mut enum_ptr);
        if hr < 0 { return Err(format!("IMMDeviceEnumerator: hr=0x{hr:08X}")); }
        let client = activate_endpoint(enum_ptr, direction, device_id)?;
        // Get native mix format (slot 8): позволяет корректно работать с разными драйверами и loopback.
        let get_mix: extern "system" fn(*mut core::ffi::c_void, *mut *mut u8) -> isize = { let v = *(client as *mut VT); std::mem::transmute(*v.add(8)) };
        let mut fmt: *mut u8 = std::ptr::null_mut();
        let hr = get_mix(client, &mut fmt);
        if hr < 0 || fmt.is_null() { return Err(format!("IAudioClient::GetMixFormat: hr=0x{hr:08X}")); }
        let fmt_tag = *(fmt as *const u16);
        let channels = *(fmt.add(2) as *const u16) as usize;
        let rate = *(fmt.add(4) as *const u32);
        let block_align = *(fmt.add(12) as *const u16) as usize;
        let bits = *(fmt.add(14) as *const u16) as usize;
        let mut is_float = fmt_tag == 3;
        let mut is_pcm = fmt_tag == 1;
        if fmt_tag == 0xFFFE {
            let sub_id = *(fmt.add(24) as *const u32);
            is_float = sub_id == 3;
            is_pcm = sub_id == 1;
        }
        if channels == 0 || rate == 0 || block_align == 0 || (!is_float && !is_pcm) {
            CoTaskMemFree(fmt as *mut core::ffi::c_void);
            return Err(format!("Неподдерживаемый формат устройства: tag={fmt_tag} channels={channels} rate={rate} bits={bits}"));
        }
        // IAudioClient: Initialize (slot 3), Start (slot 10), Stop (slot 11), GetService (slot 14)
        const SLOT_INITIALIZE: usize = 3;
        const SLOT_START: usize = 10;
        const SLOT_STOP: usize = 11;
        const SLOT_GETSERVICE: usize = 14;
        let flags = if loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0u32 };
        let init: extern "system" fn(*mut core::ffi::c_void, i32, u32, i64, i64, *const u8, *const Guid) -> isize = { let v = *(client as *mut VT); std::mem::transmute(*v.add(SLOT_INITIALIZE)) };
        let mut hr = init(client, AUDCLNT_SHAREMODE_SHARED, flags, 10_000_000, 0, fmt as *const u8, std::ptr::null());
        if hr < 0 { hr = init(client, AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, fmt as *const u8, std::ptr::null()); }
        CoTaskMemFree(fmt as *mut core::ffi::c_void);
        if hr < 0 { return Err(format!("IAudioClient::Initialize: hr=0x{hr:08X}")); }
        let mut capture: *mut core::ffi::c_void = std::ptr::null_mut();
        let get_service: extern "system" fn(*mut core::ffi::c_void, *const Guid, *mut *mut core::ffi::c_void) -> isize = { let v = *(client as *mut VT); std::mem::transmute(*v.add(SLOT_GETSERVICE)) };
        let hr = get_service(client, &IID_IAUDIO_CAPTURE_CLIENT, &mut capture);
        if hr < 0 { return Err(format!("GetService(IAudioCaptureClient): hr=0x{hr:08X}")); }
        let start: extern "system" fn(*mut core::ffi::c_void) -> isize = { let v = *(client as *mut VT); std::mem::transmute(*v.add(SLOT_START)) };
        let hr = start(client);
        if hr < 0 { return Err(format!("IAudioClient::Start: hr=0x{hr:08X}")); }
        const CC_GETBUFFER: usize = 3;
        const CC_RELEASEBUFFER: usize = 4;
        const CC_NEXTPACKET: usize = 5;
        let mut resampler = Resampler::new(rate);
        let mut mono: Vec<f32> = Vec::new();
        while !stop.load(Ordering::Relaxed) {
            let mut packet = 0u32;
            let next_fn: extern "system" fn(*mut core::ffi::c_void, *mut u32) -> isize = { let v = *(capture as *mut VT); std::mem::transmute(*v.add(CC_NEXTPACKET)) };
            let hr = next_fn(capture, &mut packet);
            if hr < 0 { break; }
            if packet == 0 { std::thread::sleep(std::time::Duration::from_millis(5)); continue; }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            let get_buf: extern "system" fn(*mut core::ffi::c_void, *mut *mut u8, *mut u32, *mut u32, *mut u64, *mut u64) -> isize = { let v = *(capture as *mut VT); std::mem::transmute(*v.add(CC_GETBUFFER)) };
            let hr = get_buf(capture, &mut data, &mut frames, &mut flags, std::ptr::null_mut(), std::ptr::null_mut());
            if hr < 0 { break; }
            let n = frames as usize;
            if n > 0 {
                mono.clear();
                mono.resize(n, 0.0f32);
                if (flags & 2) == 0 && !data.is_null() {
                    let bytes = std::slice::from_raw_parts(data, n * block_align);
                    for i in 0..n {
                        let base = i * block_align;
                        let mut sum = 0.0f32;
                        for c in 0..channels {
                            let off = base + c * (block_align / channels);
                            let v = if is_float {
                                if off + 4 <= bytes.len() { f32::from_le_bytes([bytes[off], bytes[off+1], bytes[off+2], bytes[off+3]]) } else { 0.0 }
                            } else if bits == 16 {
                                if off + 2 <= bytes.len() { i16::from_le_bytes([bytes[off], bytes[off+1]]) as f32 / 32768.0 } else { 0.0 }
                            } else if bits == 24 {
                                if off + 3 <= bytes.len() { let raw = (bytes[off] as i32) | ((bytes[off+1] as i32) << 8) | ((bytes[off+2] as i32) << 16); let v = if raw & 0x800000 != 0 { raw - 0x1000000 } else { raw }; v as f32 / 8388608.0 } else { 0.0 }
                            } else if bits == 32 {
                                if off + 4 <= bytes.len() { i32::from_le_bytes([bytes[off], bytes[off+1], bytes[off+2], bytes[off+3]]) as f32 / 2147483648.0 } else { 0.0 }
                            } else { 0.0 };
                            sum += v;
                        }
                        mono[i] = sum / channels as f32;
                    }
                }
                let out = resampler.process(&mono);
                sink.push(&out);
            }
            let rel: extern "system" fn(*mut core::ffi::c_void, u32) -> isize = { let v = *(capture as *mut VT); std::mem::transmute(*v.add(CC_RELEASEBUFFER)) };
            let _ = rel(capture, frames);
        }
        let stop_fn: extern "system" fn(*mut core::ffi::c_void) -> isize = { let v = *(client as *mut VT); std::mem::transmute(*v.add(SLOT_STOP)) };
        let _ = stop_fn(client);
        if co_ok { CoUninitialize(); }
        Ok(())
    }
}
