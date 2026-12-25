use std::ffi::c_void;
pub use windows_sys::core::{GUID, HRESULT};

pub type Ptr = *mut c_void;

pub const S_OK: HRESULT = 0;
pub const S_FALSE: HRESULT = 1;
pub const E_POINTER: HRESULT = 0x80004003u32 as i32;
pub const E_NOINTERFACE: HRESULT = 0x80004002u32 as i32;
pub const E_OUTOFMEMORY: HRESULT = 0x8007000Eu32 as i32;
pub const E_INVALIDARG: HRESULT = 0x80070057u32 as i32;
pub const CLASS_E_CLASSNOTAVAILABLE: HRESULT = 0x80040111u32 as i32;
pub const APOERR_ALREADY_INITIALIZED: HRESULT = 0x887D0001u32 as i32;
pub const APOERR_FORMAT_NOT_SUPPORTED: HRESULT = 0x887D0003u32 as i32;
pub const APOERR_ALREADY_UNLOCKED: HRESULT = 0x887D0006u32 as i32;
pub const APOERR_NUM_CONNECTIONS_INVALID: HRESULT = 0x887D0007u32 as i32;
pub const APOERR_INVALID_CONNECTION_FORMAT: HRESULT = 0x887D0009u32 as i32;
pub const APOERR_APO_LOCKED: HRESULT = 0x887D000Au32 as i32;

pub const CLSID_OXYPAD: GUID = GUID::from_u128(0x2A4EC871_25EE_4D61_A2B5_DC6C3D8A26ED);
pub const IID_UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_C000_000000000046);
pub const IID_CLASS_FACTORY: GUID = GUID::from_u128(0x00000001_0000_0000_C000_000000000046);
pub const IID_APO: GUID = GUID::from_u128(0xFD7F2B29_24D0_4B5C_B177_592C39F9CA10);
pub const IID_APO_RT: GUID = GUID::from_u128(0x9E1D6A6D_DDBC_4E95_A4C7_AD64BA37846C);
pub const IID_APO_CONFIG: GUID = GUID::from_u128(0x0E5ED805_ABA6_49C3_8F9A_2B8C889C4FA8);
pub const IID_SYSTEM_EFFECTS: GUID = GUID::from_u128(0x5FA00F27_ADD6_499A_8A9D_6B98521FA75B);
pub const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00AA00389B71);

pub const BUFFER_VALID: u32 = 1;
pub const BUFFER_SILENT: u32 = 2;

pub fn same(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

pub fn guid_u128(g: &GUID) -> u128 {
    (g.data1 as u128) << 96 | (g.data2 as u128) << 80 | (g.data3 as u128) << 64 | u64::from_be_bytes(g.data4) as u128
}

pub fn parse_guid(s: &str) -> Option<u128> {
    let hex: String = s.trim().strip_prefix('{')?.strip_suffix('}')?.split('-').collect();
    if hex.len() == 32 { u128::from_str_radix(&hex, 16).ok() } else { None }
}

pub fn format_guid(v: u128) -> String {
    let h = format!("{v:032x}");
    format!("{{{}-{}-{}-{}-{}}}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UncompressedFormat {
    pub subtype: GUID,
    pub channels: u32,
    pub container_bytes: u32,
    pub valid_bits: u32,
    pub rate: f32,
    pub channel_mask: u32,
}

#[repr(C)]
pub struct ConnectionDescriptor {
    pub kind: i32,
    pub buffer: usize,
    pub max_frames: u32,
    pub format: Ptr,
    pub signature: u32,
}

#[repr(C)]
pub struct ConnectionProperty {
    pub buffer: usize,
    pub valid_frames: u32,
    pub flags: u32,
    pub signature: u32,
}

#[repr(C)]
pub struct RegProperties {
    pub clsid: GUID,
    pub flags: u32,
    pub name: [u16; 256],
    pub copyright: [u16; 256],
    pub major: u32,
    pub minor: u32,
    pub min_in: u32,
    pub max_in: u32,
    pub min_out: u32,
    pub max_out: u32,
    pub max_instances: u32,
    pub num_interfaces: u32,
    pub interfaces: [GUID; 1],
}

#[repr(C)]
pub struct UnknownVtbl {
    pub query: unsafe extern "system" fn(Ptr, *const GUID, *mut Ptr) -> HRESULT,
    pub add_ref: unsafe extern "system" fn(Ptr) -> u32,
    pub release: unsafe extern "system" fn(Ptr) -> u32,
}

type IsFormat = unsafe extern "system" fn(Ptr, Ptr, Ptr, *mut Ptr) -> HRESULT;

#[repr(C)]
pub struct ApoVtbl {
    pub base: UnknownVtbl,
    pub reset: unsafe extern "system" fn(Ptr) -> HRESULT,
    pub get_latency: unsafe extern "system" fn(Ptr, *mut i64) -> HRESULT,
    pub get_registration: unsafe extern "system" fn(Ptr, *mut *mut RegProperties) -> HRESULT,
    pub initialize: unsafe extern "system" fn(Ptr, u32, *mut u8) -> HRESULT,
    pub is_input: IsFormat,
    pub is_output: IsFormat,
    pub input_channels: unsafe extern "system" fn(Ptr, *mut u32) -> HRESULT,
}

type Conns = *mut *mut ConnectionProperty;
type Descs = *mut *mut ConnectionDescriptor;

#[repr(C)]
pub struct RtVtbl {
    pub base: UnknownVtbl,
    pub process: unsafe extern "system" fn(Ptr, u32, Conns, u32, Conns),
    pub calc_input: unsafe extern "system" fn(Ptr, u32) -> u32,
    pub calc_output: unsafe extern "system" fn(Ptr, u32) -> u32,
}

#[repr(C)]
pub struct ConfigVtbl {
    pub base: UnknownVtbl,
    pub lock: unsafe extern "system" fn(Ptr, u32, Descs, u32, Descs) -> HRESULT,
    pub unlock: unsafe extern "system" fn(Ptr) -> HRESULT,
}

#[repr(C)]
pub struct MediaTypeVtbl {
    pub base: UnknownVtbl,
    pub is_compressed: unsafe extern "system" fn(Ptr, *mut i32) -> HRESULT,
    pub is_equal: unsafe extern "system" fn(Ptr, Ptr, *mut u32) -> HRESULT,
    pub wave_format: unsafe extern "system" fn(Ptr) -> *const c_void,
    pub uncompressed: unsafe extern "system" fn(Ptr, *mut UncompressedFormat) -> HRESULT,
}

#[repr(C)]
pub struct FactoryVtbl {
    pub base: UnknownVtbl,
    pub create: unsafe extern "system" fn(Ptr, Ptr, *const GUID, *mut Ptr) -> HRESULT,
    pub lock_server: unsafe extern "system" fn(Ptr, i32) -> HRESULT,
}

#[repr(C)]
pub struct PropertyKey {
    pub fmtid: GUID,
    pub pid: u32,
}

#[repr(C)]
pub struct PropVariant {
    pub vt: u16,
    pub reserved: [u16; 3],
    pub value: usize,
    pub extra: usize,
}

#[repr(C)]
pub struct PropertyStoreVtbl {
    pub base: UnknownVtbl,
    pub count: usize,
    pub at: usize,
    pub get: unsafe extern "system" fn(Ptr, *const PropertyKey, *mut PropVariant) -> HRESULT,
}

#[link(name = "ole32")]
extern "system" {
    pub fn CoTaskMemAlloc(cb: usize) -> Ptr;
    pub fn CoTaskMemFree(p: Ptr);
    pub fn CoCreateInstance(clsid: *const GUID, outer: Ptr, ctx: u32, iid: *const GUID, out: *mut Ptr) -> HRESULT;
    pub fn PropVariantClear(v: *mut PropVariant) -> HRESULT;
}

pub unsafe fn vtbl<'a, T>(p: Ptr) -> &'a T {
    &**(p as *const *const T)
}
