use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering::*};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::Threading::*;

pub const MAX_SLOTS: u32 = 8;
pub const CHUNK_BYTES: usize = 0x40000;
pub const CHUNK_SAMPLES: usize = CHUNK_BYTES / 4;
const DATA_OFFSET: usize = 256;
const MAP_BYTES: usize = DATA_OFFSET + CHUNK_BYTES;
const MAGIC: u32 = 0x3144_5052;

const SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;LS)(A;;GA;;;BA)(A;;GA;;;OW)(A;;GRGWGX;;;IU)";

#[repr(C)]
pub struct Header {
    magic: AtomicU32,
    owner: AtomicU32,
    pub rate: AtomicU32,
    pub channels: AtomicU32,
    pub endpoint: [AtomicU32; 4],
    pub heartbeat: AtomicU32,
    pub gen: AtomicU32,
    pub paused: AtomicU32,
    sound_gain: AtomicU32,
    voice_gain: AtomicU32,
    chunk_ready: AtomicU32,
    chunk_gen: AtomicU32,
    chunk_samples: AtomicU32,
}

impl Header {
    pub fn sound_gain(&self) -> f32 {
        sane_gain(f32::from_bits(self.sound_gain.load(Relaxed)))
    }
    pub fn voice_gain(&self) -> f32 {
        sane_gain(f32::from_bits(self.voice_gain.load(Relaxed)))
    }
    pub fn set_gains(&self, sound: f32, voice: f32) {
        self.sound_gain.store(sound.to_bits(), Relaxed);
        self.voice_gain.store(voice.to_bits(), Relaxed);
    }
}

fn sane_gain(g: f32) -> f32 {
    if g.is_finite() { g.clamp(0.0, 4.0) } else { 0.0 }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

struct Handle(HANDLE);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct Link {
    view: *mut c_void,
    _map: Handle,
    data: Handle,
    space: Handle,
}
unsafe impl Send for Link {}
unsafe impl Sync for Link {}
impl Drop for Link {
    fn drop(&mut self) {
        unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.view }) };
    }
}

fn names(ns: &str, slot: u32) -> [Vec<u16>; 3] {
    ["Map", "Data", "Space"].map(|k| wide(&format!("{ns}\\Oxypad{k}1.{slot}")))
}

impl Link {
    fn header(&self) -> &Header {
        unsafe { &*(self.view as *const Header) }
    }
    fn chunk(&self) -> *mut f32 {
        unsafe { (self.view as *mut u8).add(DATA_OFFSET) as *mut f32 }
    }

    fn create(ns: &str, slot: u32, sa: &SECURITY_ATTRIBUTES) -> Result<Link, u32> {
        let [m, d, s] = names(ns, slot);
        unsafe {
            let map = CreateFileMappingW(INVALID_HANDLE_VALUE, sa, PAGE_READWRITE, 0, MAP_BYTES as u32, m.as_ptr());
            if map.is_null() {
                return Err(GetLastError());
            }
            let map = Handle(map);
            let data = CreateEventW(sa, 0, 0, d.as_ptr());
            if data.is_null() {
                return Err(GetLastError());
            }
            let data = Handle(data);
            let space = CreateEventW(sa, 0, 0, s.as_ptr());
            if space.is_null() {
                return Err(GetLastError());
            }
            Self::view(map, data, Handle(space))
        }
    }

    fn open(ns: &str, slot: u32) -> Result<Link, u32> {
        let [m, d, s] = names(ns, slot);
        const EVENT: u32 = EVENT_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE;
        unsafe {
            let map = OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, 0, m.as_ptr());
            if map.is_null() {
                return Err(GetLastError());
            }
            let map = Handle(map);
            let data = OpenEventW(EVENT, 0, d.as_ptr());
            if data.is_null() {
                return Err(GetLastError());
            }
            let data = Handle(data);
            let space = OpenEventW(EVENT, 0, s.as_ptr());
            if space.is_null() {
                return Err(GetLastError());
            }
            Self::view(map, data, Handle(space))
        }
    }

    unsafe fn view(map: Handle, data: Handle, space: Handle) -> Result<Link, u32> {
        let v = MapViewOfFile(map.0, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, MAP_BYTES);
        if v.Value.is_null() {
            return Err(GetLastError());
        }
        Ok(Link { view: v.Value, _map: map, data, space })
    }
}

pub struct ApoLink(Link);

impl ApoLink {
    pub fn claim(endpoint: u128, rate: u32, channels: u32) -> Option<ApoLink> {
        let mut sd = std::ptr::null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(SDDL).as_ptr(), 1, &mut sd, std::ptr::null_mut())
        };
        if ok == 0 {
            return None;
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let mut found = None;
        for slot in 0..MAX_SLOTS {
            let link = match Link::create("Global", slot, &sa) {
                Err(ERROR_ACCESS_DENIED) => Link::create("Local", slot, &sa),
                other => other,
            };
            let Ok(link) = link else { continue };
            let h = link.header();
            if h.owner.compare_exchange(0, 1, AcqRel, Relaxed).is_err() {
                continue;
            }
            h.rate.store(rate, Relaxed);
            h.channels.store(channels, Relaxed);
            for (i, w) in h.endpoint.iter().enumerate() {
                w.store((endpoint >> (32 * i)) as u32, Relaxed);
            }
            h.chunk_ready.store(0, Relaxed);
            h.paused.store(0, Relaxed);
            h.set_gains(1.0, 1.0);
            h.magic.store(MAGIC, Release);
            found = Some(ApoLink(link));
            break;
        }
        unsafe { LocalFree(sd) };
        found
    }

    pub fn header(&self) -> &Header {
        self.0.header()
    }

    pub fn receive(&self, out: &mut Vec<f32>, timeout_ms: u32) -> Option<u32> {
        let h = self.header();
        if h.chunk_ready.load(Acquire) == 0 {
            unsafe { WaitForSingleObject(self.0.data.0, timeout_ms) };
            if h.chunk_ready.load(Acquire) == 0 {
                return None;
            }
        }
        let n = (h.chunk_samples.load(Relaxed) as usize).min(CHUNK_SAMPLES);
        out.clear();
        out.reserve(n);
        unsafe {
            std::ptr::copy_nonoverlapping(self.0.chunk(), out.as_mut_ptr(), n);
            out.set_len(n);
        }
        Some(h.chunk_gen.load(Relaxed))
    }

    pub fn release_chunk(&self) {
        self.header().chunk_ready.store(0, Release);
        unsafe { SetEvent(self.0.space.0) };
    }
}

impl Drop for ApoLink {
    fn drop(&mut self) {
        self.header().owner.store(0, Release);
        unsafe { SetEvent(self.0.space.0) };
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum SendError {
    Cancelled,
    Gone,
    Idle,
}

pub struct HostLink(Link);

impl HostLink {
    pub fn open_all() -> Vec<HostLink> {
        (0..MAX_SLOTS)
            .flat_map(|slot| ["Global", "Local"].map(|ns| Link::open(ns, slot)))
            .flatten()
            .map(HostLink)
            .filter(|l| l.alive())
            .collect()
    }

    pub fn header(&self) -> &Header {
        self.0.header()
    }

    pub fn alive(&self) -> bool {
        let h = self.header();
        h.magic.load(Acquire) == MAGIC && h.owner.load(Acquire) == 1
    }

    pub fn endpoint(&self) -> u128 {
        let e = &self.header().endpoint;
        (0..4).fold(0, |a, i| a | (e[i].load(Relaxed) as u128) << (32 * i))
    }

    pub fn next_gen(&self) -> u32 {
        self.header().gen.fetch_add(1, AcqRel).wrapping_add(1)
    }

    pub fn send(&self, gen: u32, samples: &[f32]) -> Result<(), SendError> {
        let ch = (self.header().channels.load(Relaxed) as usize).clamp(1, 32);
        samples.chunks(CHUNK_SAMPLES / ch * ch).try_for_each(|c| self.send_chunk(gen, c))
    }

    fn send_chunk(&self, gen: u32, samples: &[f32]) -> Result<(), SendError> {
        let h = self.header();
        let mut beat = h.heartbeat.load(Relaxed);
        let mut last_beat = Instant::now();
        loop {
            if h.gen.load(Acquire) != gen {
                return Err(SendError::Cancelled);
            }
            if !self.alive() {
                return Err(SendError::Gone);
            }
            if h.chunk_ready.load(Acquire) == 0 {
                break;
            }
            let now = h.heartbeat.load(Relaxed);
            if now != beat {
                beat = now;
                last_beat = Instant::now();
            } else if last_beat.elapsed() > Duration::from_secs(2) {
                return Err(SendError::Idle);
            }
            unsafe { WaitForSingleObject(self.0.space.0, 50) };
        }
        unsafe { std::ptr::copy_nonoverlapping(samples.as_ptr(), self.0.chunk(), samples.len()) };
        h.chunk_samples.store(samples.len() as u32, Relaxed);
        h.chunk_gen.store(gen, Relaxed);
        h.chunk_ready.store(1, Release);
        unsafe { SetEvent(self.0.data.0) };
        Ok(())
    }
}

const _: () = assert!(std::mem::size_of::<Header>() <= DATA_OFFSET);
