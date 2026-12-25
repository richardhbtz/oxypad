pub mod abi;
mod mix;

use abi::*;
use mix::Mixer;
use std::cell::UnsafeCell;
use std::mem::{offset_of, size_of};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering::*};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

pub const DEVICES_KEY: &str = r"SOFTWARE\Oxypad\Devices";
pub const ORIGINAL_APO: &str = "OriginalApo";
const FLAGS_DEFAULT: u32 = 0xE;

static OBJECTS: AtomicU32 = AtomicU32::new(0);

struct Child {
    apo: Ptr,
    rt: Ptr,
    config: Ptr,
}

impl Child {
    unsafe fn create(clsid: &GUID) -> Option<Child> {
        const CLSCTX_INPROC_SERVER: u32 = 1;
        let mut c = Child { apo: null_mut(), rt: null_mut(), config: null_mut() };
        if CoCreateInstance(clsid, null_mut(), CLSCTX_INPROC_SERVER, &IID_APO, &mut c.apo) < 0 {
            c.apo = null_mut();
            return None;
        }
        let query = vtbl::<UnknownVtbl>(c.apo).query;
        if query(c.apo, &IID_APO_RT, &mut c.rt) < 0 || query(c.apo, &IID_APO_CONFIG, &mut c.config) < 0 {
            return None;
        }
        Some(c)
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        for p in [self.config, self.rt, self.apo] {
            if !p.is_null() {
                unsafe { (vtbl::<UnknownVtbl>(p).release)(p) };
            }
        }
    }
}

struct State {
    initialized: bool,
    locked: bool,
    endpoint: u128,
    channels: u32,
    child: Option<Child>,
    mixer: Option<Mixer>,
}

#[repr(C)]
struct Apo {
    inner: *const UnknownVtbl,
    apo: *const ApoVtbl,
    rt: *const RtVtbl,
    config: *const ConfigVtbl,
    effects: *const UnknownVtbl,
    refs: AtomicU32,
    outer: Ptr,
    state: UnsafeCell<State>,
}

const APO: usize = offset_of!(Apo, apo);
const RT: usize = offset_of!(Apo, rt);
const CONFIG: usize = offset_of!(Apo, config);
const EFFECTS: usize = offset_of!(Apo, effects);

unsafe fn object<'a, const OFFSET: usize>(this: Ptr) -> &'a Apo {
    &*((this as *const u8).sub(OFFSET) as *const Apo)
}

#[allow(clippy::mut_from_ref)]
unsafe fn state<'a, const OFFSET: usize>(this: Ptr) -> &'a mut State {
    &mut *object::<OFFSET>(this).state.get()
}

unsafe extern "system" fn inner_query(this: Ptr, iid: *const GUID, out: *mut Ptr) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let o = object::<0>(this);
    let iid = &*iid;
    let p: Ptr = if same(iid, &IID_UNKNOWN) {
        this
    } else if same(iid, &IID_APO) {
        &o.apo as *const _ as Ptr
    } else if same(iid, &IID_APO_RT) {
        &o.rt as *const _ as Ptr
    } else if same(iid, &IID_APO_CONFIG) {
        &o.config as *const _ as Ptr
    } else if same(iid, &IID_SYSTEM_EFFECTS) {
        &o.effects as *const _ as Ptr
    } else {
        *out = null_mut();
        return E_NOINTERFACE;
    };
    (vtbl::<UnknownVtbl>(p).add_ref)(p);
    *out = p;
    S_OK
}

unsafe extern "system" fn inner_add_ref(this: Ptr) -> u32 {
    object::<0>(this).refs.fetch_add(1, Relaxed) + 1
}

unsafe extern "system" fn inner_release(this: Ptr) -> u32 {
    let left = object::<0>(this).refs.fetch_sub(1, AcqRel) - 1;
    if left == 0 {
        drop(Box::from_raw(this as *mut Apo));
        OBJECTS.fetch_sub(1, AcqRel);
    }
    left
}

unsafe extern "system" fn query<const OFFSET: usize>(this: Ptr, iid: *const GUID, out: *mut Ptr) -> HRESULT {
    let outer = object::<OFFSET>(this).outer;
    (vtbl::<UnknownVtbl>(outer).query)(outer, iid, out)
}
unsafe extern "system" fn add_ref<const OFFSET: usize>(this: Ptr) -> u32 {
    let outer = object::<OFFSET>(this).outer;
    (vtbl::<UnknownVtbl>(outer).add_ref)(outer)
}
unsafe extern "system" fn release<const OFFSET: usize>(this: Ptr) -> u32 {
    let outer = object::<OFFSET>(this).outer;
    (vtbl::<UnknownVtbl>(outer).release)(outer)
}

const fn delegating<const OFFSET: usize>() -> UnknownVtbl {
    UnknownVtbl { query: query::<OFFSET>, add_ref: add_ref::<OFFSET>, release: release::<OFFSET> }
}

static INNER_VTBL: UnknownVtbl = UnknownVtbl { query: inner_query, add_ref: inner_add_ref, release: inner_release };
static EFFECTS_VTBL: UnknownVtbl = delegating::<EFFECTS>();
static APO_VTBL: ApoVtbl = ApoVtbl {
    base: delegating::<APO>(),
    reset,
    get_latency,
    get_registration,
    initialize,
    is_input,
    is_output,
    input_channels,
};
static RT_VTBL: RtVtbl = RtVtbl { base: delegating::<RT>(), process, calc_input: calc_frames, calc_output: calc_frames };
static CONFIG_VTBL: ConfigVtbl = ConfigVtbl { base: delegating::<CONFIG>(), lock, unlock };


unsafe extern "system" fn reset(this: Ptr) -> HRESULT {
    match &state::<APO>(this).child {
        Some(c) => (vtbl::<ApoVtbl>(c.apo).reset)(c.apo),
        None => S_OK,
    }
}

unsafe extern "system" fn get_latency(this: Ptr, out: *mut i64) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    *out = 0;
    match &state::<APO>(this).child {
        Some(c) => (vtbl::<ApoVtbl>(c.apo).get_latency)(c.apo, out),
        None => S_OK,
    }
}

unsafe extern "system" fn get_registration(_: Ptr, out: *mut *mut RegProperties) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    let p = CoTaskMemAlloc(size_of::<RegProperties>()) as *mut RegProperties;
    *out = p;
    if p.is_null() {
        return E_OUTOFMEMORY;
    }
    let mut name = [0u16; 256];
    for (d, s) in name.iter_mut().zip("Oxypad".encode_utf16()) {
        *d = s;
    }
    p.write(RegProperties {
        clsid: CLSID_OXYPAD,
        flags: FLAGS_DEFAULT,
        name,
        copyright: [0; 256],
        major: 1,
        minor: 0,
        min_in: 1,
        max_in: 1,
        min_out: 1,
        max_out: 1,
        max_instances: u32::MAX,
        num_interfaces: 1,
        interfaces: [IID_APO],
    });
    S_OK
}

const ENDPOINT_PROPERTIES: usize = 24;

unsafe extern "system" fn initialize(this: Ptr, size: u32, data: *mut u8) -> HRESULT {
    let st = state::<APO>(this);
    if st.initialized {
        return APOERR_ALREADY_INITIALIZED;
    }
    if size > 0 && data.is_null() {
        return E_INVALIDARG;
    }
    if size as usize >= ENDPOINT_PROPERTIES + size_of::<Ptr>() {
        let store = (data.add(ENDPOINT_PROPERTIES) as *const Ptr).read_unaligned();
        if !store.is_null() {
            st.endpoint = endpoint_id(store).unwrap_or(0);
        }
    }
    if let Some(clsid) = original_apo(st.endpoint) {
        if let Some(child) = Child::create(&clsid) {
            let mut blob = std::slice::from_raw_parts(data, size as usize).to_vec();
            if blob.len() >= 20 {
                (blob.as_mut_ptr().add(4) as *mut GUID).write_unaligned(clsid);
            }
            if (vtbl::<ApoVtbl>(child.apo).initialize)(child.apo, size, blob.as_mut_ptr()) >= 0 {
                st.child = Some(child);
            }
        }
    }
    st.initialized = true;
    S_OK
}

unsafe fn endpoint_id(store: Ptr) -> Option<u128> {
    const VT_LPWSTR: u16 = 31;
    let key = PropertyKey { fmtid: GUID::from_u128(0x1DA5D803_D492_4EDD_8C23_E0C0FFEE7F0E), pid: 4 };
    let mut v = PropVariant { vt: 0, reserved: [0; 3], value: 0, extra: 0 };
    if (vtbl::<PropertyStoreVtbl>(store).get)(store, &key, &mut v) < 0 {
        return None;
    }
    let mut id = None;
    if v.vt == VT_LPWSTR && v.value != 0 {
        let p = v.value as *const u16;
        let len = (0..64).take_while(|&i| *p.add(i) != 0).count();
        id = parse_guid(&String::from_utf16_lossy(std::slice::from_raw_parts(p, len)));
    }
    PropVariantClear(&mut v);
    id
}

unsafe fn original_apo(endpoint: u128) -> Option<GUID> {
    if endpoint == 0 {
        return None;
    }
    let key = oxypad_link::wide(&format!("{DEVICES_KEY}\\{}", format_guid(endpoint)));
    let value = oxypad_link::wide(ORIGINAL_APO);
    let mut buf = [0u16; 64];
    let mut bytes = size_of::<[u16; 64]>() as u32;
    let r = RegGetValueW(
        HKEY_LOCAL_MACHINE,
        key.as_ptr(),
        value.as_ptr(),
        RRF_RT_REG_SZ,
        null_mut(),
        buf.as_mut_ptr() as Ptr,
        &mut bytes,
    );
    if r != 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let id = parse_guid(&String::from_utf16_lossy(&buf[..len]))?;
    (id != 0 && id != guid_u128(&CLSID_OXYPAD)).then(|| GUID::from_u128(id))
}

unsafe fn format_of(media: Ptr) -> Option<UncompressedFormat> {
    if media.is_null() {
        return None;
    }
    let mut f = std::mem::zeroed::<UncompressedFormat>();
    let ok = (vtbl::<MediaTypeVtbl>(media).uncompressed)(media, &mut f) >= 0;
    (ok && same(&f.subtype, &SUBTYPE_IEEE_FLOAT)
        && f.container_bytes == 4
        && (1..=32).contains(&f.channels)
        && (8_000.0..=384_000.0).contains(&f.rate))
    .then_some(f)
}

unsafe fn negotiate(opposite: Ptr, requested: Ptr, out: *mut Ptr) -> HRESULT {
    if out.is_null() || requested.is_null() {
        return E_POINTER;
    }
    *out = null_mut();
    let other = format_of(opposite);
    let (pick, hr) = match (format_of(requested), &other) {
        (Some(_), None) if opposite.is_null() => (requested, S_OK),
        (Some(r), Some(o)) if r.channels == o.channels && r.rate == o.rate => (requested, S_OK),
        (_, Some(_)) => (opposite, S_FALSE),
        _ => return APOERR_FORMAT_NOT_SUPPORTED,
    };
    (vtbl::<UnknownVtbl>(pick).add_ref)(pick);
    *out = pick;
    hr
}

unsafe extern "system" fn is_input(this: Ptr, opposite: Ptr, requested: Ptr, out: *mut Ptr) -> HRESULT {
    if let Some(c) = &state::<APO>(this).child {
        if format_of(requested).is_some() {
            return (vtbl::<ApoVtbl>(c.apo).is_input)(c.apo, opposite, requested, out);
        }
    }
    negotiate(opposite, requested, out)
}

unsafe extern "system" fn is_output(this: Ptr, opposite: Ptr, requested: Ptr, out: *mut Ptr) -> HRESULT {
    if let Some(c) = &state::<APO>(this).child {
        if format_of(requested).is_some() {
            return (vtbl::<ApoVtbl>(c.apo).is_output)(c.apo, opposite, requested, out);
        }
    }
    negotiate(opposite, requested, out)
}

unsafe extern "system" fn input_channels(this: Ptr, out: *mut u32) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    *out = state::<APO>(this).channels;
    S_OK
}


unsafe extern "system" fn lock(
    this: Ptr,
    num_in: u32,
    ins: *mut *mut ConnectionDescriptor,
    num_out: u32,
    outs: *mut *mut ConnectionDescriptor,
) -> HRESULT {
    let st = state::<CONFIG>(this);
    if st.locked {
        return APOERR_APO_LOCKED;
    }
    if num_in != 1 || num_out != 1 {
        return APOERR_NUM_CONNECTIONS_INVALID;
    }
    if ins.is_null() || outs.is_null() || (*ins).is_null() || (*outs).is_null() {
        return E_POINTER;
    }
    let (Some(fi), Some(fo)) = (format_of((**ins).format), format_of((**outs).format)) else {
        return APOERR_INVALID_CONNECTION_FORMAT;
    };
    if fi.rate != fo.rate || fi.channels != fo.channels {
        return APOERR_INVALID_CONNECTION_FORMAT;
    }
    if let Some(c) = &st.child {
        let hr = (vtbl::<ConfigVtbl>(c.config).lock)(c.config, num_in, ins, num_out, outs);
        if hr < 0 {
            return hr;
        }
    }
    st.channels = fi.channels;
    st.mixer = Mixer::start(st.endpoint, fi.rate as u32, fi.channels);
    st.locked = true;
    S_OK
}

unsafe extern "system" fn unlock(this: Ptr) -> HRESULT {
    let st = state::<CONFIG>(this);
    if !st.locked {
        return APOERR_ALREADY_UNLOCKED;
    }
    st.locked = false;
    st.mixer = None;
    match &st.child {
        Some(c) => (vtbl::<ConfigVtbl>(c.config).unlock)(c.config),
        None => S_OK,
    }
}


unsafe extern "system" fn process(
    this: Ptr,
    num_in: u32,
    ins: *mut *mut ConnectionProperty,
    num_out: u32,
    outs: *mut *mut ConnectionProperty,
) {
    let st = state::<RT>(this);
    if num_in == 0 || num_out == 0 {
        return;
    }
    let (i, o) = (&**ins, &mut **outs);
    if let Some(c) = &st.child {
        (vtbl::<RtVtbl>(c.rt).process)(c.rt, num_in, ins, num_out, outs);
    } else {
        let n = i.valid_frames as usize * st.channels as usize;
        match i.flags {
            BUFFER_VALID if i.buffer != o.buffer => {
                std::ptr::copy(i.buffer as *const f32, o.buffer as *mut f32, n);
            }
            BUFFER_SILENT => std::ptr::write_bytes(o.buffer as *mut f32, 0, n),
            _ => {}
        }
        o.valid_frames = i.valid_frames;
        o.flags = i.flags;
    }
    if o.flags != BUFFER_VALID && o.flags != BUFFER_SILENT || o.buffer == 0 {
        return;
    }
    if let Some(m) = &mut st.mixer {
        let out = std::slice::from_raw_parts_mut(o.buffer as *mut f32, o.valid_frames as usize * st.channels as usize);
        if o.flags == BUFFER_SILENT {
            out.fill(0.0);
        }
        if m.process(out) {
            o.flags = BUFFER_VALID;
        }
    }
}

unsafe extern "system" fn calc_frames(_: Ptr, frames: u32) -> u32 {
    frames
}


struct Factory(#[allow(dead_code)] *const FactoryVtbl);
unsafe impl Sync for Factory {}

static FACTORY_VTBL: FactoryVtbl = FactoryVtbl {
    base: UnknownVtbl { query: factory_query, add_ref: factory_ref, release: factory_ref },
    create: factory_create,
    lock_server: factory_lock,
};
static FACTORY: Factory = Factory(&FACTORY_VTBL);

unsafe extern "system" fn factory_query(this: Ptr, iid: *const GUID, out: *mut Ptr) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let ok = same(&*iid, &IID_UNKNOWN) || same(&*iid, &IID_CLASS_FACTORY);
    *out = if ok { this } else { null_mut() };
    if ok { S_OK } else { E_NOINTERFACE }
}

unsafe extern "system" fn factory_ref(_: Ptr) -> u32 {
    1
}

unsafe extern "system" fn factory_lock(_: Ptr, lock: i32) -> HRESULT {
    if lock != 0 {
        OBJECTS.fetch_add(1, AcqRel);
    } else {
        OBJECTS.fetch_sub(1, AcqRel);
    }
    S_OK
}

unsafe extern "system" fn factory_create(_: Ptr, outer: Ptr, iid: *const GUID, out: *mut Ptr) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    *out = null_mut();
    if !outer.is_null() && !same(&*iid, &IID_UNKNOWN) {
        return E_NOINTERFACE;
    }
    let obj = Box::into_raw(Box::new(Apo {
        inner: &INNER_VTBL,
        apo: &APO_VTBL,
        rt: &RT_VTBL,
        config: &CONFIG_VTBL,
        effects: &EFFECTS_VTBL,
        refs: AtomicU32::new(1),
        outer,
        state: UnsafeCell::new(State {
            initialized: false,
            locked: false,
            endpoint: 0,
            channels: 0,
            child: None,
            mixer: None,
        }),
    }));
    OBJECTS.fetch_add(1, AcqRel);
    if outer.is_null() {
        (*obj).outer = obj as Ptr;
    }
    let hr = inner_query(obj as Ptr, iid, out);
    inner_release(obj as Ptr);
    hr
}

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(clsid: *const GUID, iid: *const GUID, out: *mut Ptr) -> HRESULT {
    if clsid.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    *out = null_mut();
    if !same(&*clsid, &CLSID_OXYPAD) {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    factory_query(&FACTORY as *const Factory as Ptr, iid, out)
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECTS.load(Acquire) == 0 { S_OK } else { S_FALSE }
}
