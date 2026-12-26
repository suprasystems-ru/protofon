//! Audio Ingestion: захват через WASAPI (микрофон и системный звук/loopback),
//! ресемплинг в 16 кГц mono на лету и кольцевой буфер скользящего окна.
use std::collections::VecDeque;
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
}

impl AudioSink {
    pub fn new(capacity: usize) -> AudioSink {
        AudioSink { ring: Mutex::new(RingBuffer::new(capacity)), rms: Mutex::new(0.0), peak: Mutex::new(0.0), frames: AtomicU64::new(0), last_error: Mutex::new(String::new()) }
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
    }
    pub fn rms(&self) -> f32 { *self.rms.lock().unwrap() }
    pub fn peak(&self) -> f32 { *self.peak.lock().unwrap() }
    pub fn set_error(&self, e: String) { *self.last_error.lock().unwrap() = e; }
    pub fn error_text(&self) -> String { self.last_error.lock().unwrap().clone() }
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

/// Перечисление устройств: по умолчанию используется системное устройство (пустой id).
pub unsafe fn enumerate_devices(direction: i32) -> Vec<DeviceInfo> {
    let name = if direction == 0 { "Системный звук (по умолчанию)" } else { "Микрофон (по умолчанию)" };
    vec![DeviceInfo { id: String::new(), name: name.to_string() }]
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
        // IAudioClient: Initialize (slot 3), GetService (slot 14), Start (slot 10), Stop (slot 11)
        const SLOT_INITIALIZE: usize = 3;
        const SLOT_START: usize = 10;
        const SLOT_STOP: usize = 11;
        const SLOT_GETSERVICE: usize = 14;
        // Сборка WAVEFORMATEX: 16 kHz, 1 канал, 16 бит, PCM; для loopback — с autoconvert.
        let wf = WaveFormat { format_tag: 1, channels: 1, samples_per_sec: TARGET_RATE, avg_bytes_per_sec: TARGET_RATE * 2, block_align: 2, bits_per_sample: 16, cb_size: 0 };
        let flags = if loopback { AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY } else { AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY };
        let init: extern "system" fn(*mut core::ffi::c_void, i32, u32, i64, i64, *const WaveFormat, *const Guid) -> isize = { let v = *(client as *mut VT); std::mem::transmute(*v.add(SLOT_INITIALIZE)) };
        let hr = init(client, AUDCLNT_SHAREMODE_SHARED, flags, 100_000_000, 0, &wf, std::ptr::null());
        if hr < 0 { return Err(format!("IAudioClient::Initialize: hr=0x{hr:08X}")); }
        let mut capture: *mut core::ffi::c_void = std::ptr::null_mut();
        let get_service: extern "system" fn(*mut core::ffi::c_void, *const Guid, *mut *mut core::ffi::c_void) -> isize = { let v = *(client as *mut VT); std::mem::transmute(*v.add(SLOT_GETSERVICE)) };
        let hr = get_service(client, &IID_IAUDIO_CAPTURE_CLIENT, &mut capture);
        if hr < 0 { return Err(format!("GetService(IAudioCaptureClient): hr=0x{hr:08X}")); }
        let start: extern "system" fn(*mut core::ffi::c_void) -> isize = { let v = *(client as *mut VT); std::mem::transmute(*v.add(SLOT_START)) };
        let hr = start(client);
        if hr < 0 { return Err(format!("IAudioClient::Start: hr=0x{hr:08X}")); }
        // IAudioCaptureClient: GetBuffer (slot 3), ReleaseBuffer (slot 4), GetNextPacketSize (slot 5)
        const CC_GETBUFFER: usize = 3;
        const CC_RELEASEBUFFER: usize = 4;
        const CC_NEXTPACKET: usize = 5;
        let mut scratch: Vec<f32> = Vec::with_capacity(TARGET_RATE as usize * 2);
        while !stop.load(Ordering::Relaxed) {
            let mut packet = 0u32;
            let next_fn: extern "system" fn(*mut core::ffi::c_void, *mut u32) -> isize = { let v = *(capture as *mut VT); std::mem::transmute(*v.add(CC_NEXTPACKET)) };
            let hr = next_fn(capture, &mut packet);
            if hr < 0 { break; }
            if packet == 0 { std::thread::sleep(std::time::Duration::from_millis(10)); continue; }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            let get_buf: extern "system" fn(*mut core::ffi::c_void, *mut *mut u8, *mut u32, *mut u32, *mut u64, *mut u64) -> isize = { let v = *(capture as *mut VT); std::mem::transmute(*v.add(CC_GETBUFFER)) };
            let hr = get_buf(capture, &mut data, &mut frames, &mut flags, std::ptr::null_mut(), std::ptr::null_mut());
            if hr < 0 { break; }
            if !data.is_null() && frames > 0 {
                let pcm = std::slice::from_raw_parts(data as *const i16, frames as usize);
                scratch.clear();
                scratch.extend(pcm.iter().map(|&s| s as f32 / 32768.0));
                sink.push(&scratch);
            }
            let rel: extern "system" fn(*mut core::ffi::c_void, u32) -> isize = { let v = *(capture as *mut VT); std::mem::transmute(*v.add(CC_RELEASEBUFFER)) };
            let _ = rel(capture, frames);
        }
        let stop_fn: extern "system" fn(*mut core::ffi::c_void) -> isize = { let v = *(client as *mut VT); std::mem::transmute(*v.add(SLOT_STOP)) };
        let _ = stop_fn(client);
        if co_ok && hr >= 0 { CoUninitialize(); }
        Ok(())
    }
}