use anyhow::{bail, ensure, Context, Result};
use oxypad_apo::abi::{format_guid, guid_u128, CLSID_OXYPAD, IID_APO};
use oxypad_apo::{DEVICES_KEY, ORIGINAL_APO};
use std::io::ErrorKind::NotFound;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use winreg::enums::*;
use winreg::{RegKey, RegValue};

const CAPTURE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture";
const AUDIO: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Audio";
const PROTECTED: &str = "DisableProtectedAudioDG";
const APP_KEY: &str = r"SOFTWARE\Oxypad";
const POLICY_BACKUP: &str = "PolicySetByOxypad";

struct Identity {
    clsid: String,
    app_key: &'static str,
    policy_backup: &'static str,
}

fn current() -> Identity {
    Identity { clsid: our_clsid(), app_key: APP_KEY, policy_backup: POLICY_BACKUP }
}

fn renamed_from() -> Identity {
    Identity {
        clsid: "{6F0B2C5E-3B7A-4D0E-9C57-52D1A8E47B31}".into(),
        app_key: r"SOFTWARE\Rustpad",
        policy_backup: "PolicySetByRustpad",
    }
}
const DLL: &str = "oxypad_apo.dll";

const NAME: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},2";
const ADAPTER: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},6";
const EFFECT: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7";
const MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},7";
const MODE_DEFAULT: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";
const COMPOSITE: [&str; 3] = [
    "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},13",
    "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},14",
    "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},15",
];
const DISABLE_FX: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";

fn hklm() -> RegKey {
    RegKey::predef(HKEY_LOCAL_MACHINE)
}
fn our_clsid() -> String {
    format_guid(guid_u128(&CLSID_OXYPAD)).to_uppercase()
}
fn com_key(clsid: &str) -> String {
    format!(r"SOFTWARE\Classes\CLSID\{clsid}")
}
fn apo_key(clsid: &str) -> String {
    format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{clsid}")
}
fn install_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into())).join("Oxypad")
}

fn optional<T>(r: std::io::Result<T>) -> Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[derive(Clone)]
pub struct Mic {
    pub id: String,
    pub name: String,
    pub active: bool,
    pub installed: bool,
}

pub fn microphones() -> Result<Vec<Mic>> {
    let root = hklm().open_subkey(CAPTURE)?;
    let mut mics = Vec::new();
    for id in root.enum_keys().flatten() {
        let key = root.open_subkey(&id)?;
        let state: u32 = key.get_value("DeviceState").unwrap_or(0);
        let Ok(props) = key.open_subkey("Properties") else { continue };
        let text = |v| props.get_value::<String, _>(v).unwrap_or_default();
        let installed = uses_us(&id);
        mics.push(Mic { id, name: format!("{} ({})", text(NAME), text(ADAPTER)), active: state == 1, installed });
    }
    Ok(mics)
}

fn fx(id: &str, access: u32) -> std::io::Result<RegKey> {
    hklm().open_subkey_with_flags(format!(r"{CAPTURE}\{id}\FxProperties"), access)
}

fn uses(id: &str, clsid: &str) -> bool {
    fx(id, KEY_READ).and_then(|k| k.get_value::<String, _>(EFFECT)).is_ok_and(|v| v.eq_ignore_ascii_case(clsid))
}
fn uses_us(id: &str) -> bool {
    uses(id, &our_clsid())
}

pub fn unsigned_allowed() -> bool {
    hklm().open_subkey(AUDIO).and_then(|k| k.get_value::<u32, _>(PROTECTED)).is_ok_and(|v| v == 1)
}

pub fn status() -> Result<()> {
    println!("APO registered:        {}", hklm().open_subkey(apo_key(&our_clsid())).is_ok());
    println!("unsigned APOs allowed: {}", unsigned_allowed());
    println!("live APO instances:    {}", oxypad_link::HostLink::open_all().len());
    println!("microphones:");
    for m in microphones()?.iter().filter(|m| m.active || m.installed) {
        let mark = if m.installed { "[oxypad]" } else { "[      ]" };
        println!("  {mark} {}{}", m.name, if m.active { "" } else { "  (not connected)" });
    }
    Ok(())
}

fn require_admin() -> Result<()> {
    let admin = unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() } != 0;
    ensure!(admin, "this needs an elevated terminal (Run as administrator)");
    Ok(())
}

pub fn install(filter: &str, allow_unsigned: bool) -> Result<()> {
    require_admin()?;
    let wanted = filter.to_lowercase();
    let mics: Vec<_> =
        microphones()?.into_iter().filter(|m| m.active && m.name.to_lowercase().contains(&wanted)).collect();
    let mic = match &mics[..] {
        [one] => one,
        [] => bail!("no active microphone matches \"{filter}\"; see `oxypad status`"),
        many => bail!("\"{filter}\" matches: {}", many.iter().map(|m| &m.name[..]).collect::<Vec<_>>().join("; ")),
    };
    install_on(mic, allow_unsigned)
}

pub fn install_by_id(id: &str, allow_unsigned: bool) -> Result<()> {
    let mics = microphones()?;
    let mic = mics.iter().find(|m| m.active && m.id == id).context("the microphone is no longer connected")?;
    install_on(mic, allow_unsigned)
}

fn install_on(mic: &Mic, allow_unsigned: bool) -> Result<()> {
    require_admin()?;
    let key = fx(&mic.id, KEY_READ | KEY_SET_VALUE)
        .context("cannot open the microphone's effect settings for writing")?;
    for v in COMPOSITE {
        if optional(key.get_raw_value(v))?.is_some() {
            bail!("{} uses a composite effect chain, which oxypad does not support yet", mic.name);
        }
    }
    if !unsigned_allowed() && !allow_unsigned {
        bail!(
            "Windows only loads signed audio effects by default, and this one is not signed.\n\
             Passing --allow-unsigned sets {PROTECTED}=1, which lets any installed audio effect\n\
             load unsigned and turns off protected audio (some DRM playback may stop working)."
        );
    }

    remove(&renamed_from())?;

    let source = std::env::current_exe()?.with_file_name(DLL);
    ensure!(source.exists(), "{} is missing; build with `cargo build --release`", source.display());
    let dir = install_dir();
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(DLL);
    if std::fs::copy(&source, &target).is_err() {
        let stamp = std::time::SystemTime::UNIX_EPOCH.elapsed()?.as_secs();
        std::fs::rename(&target, dir.join(format!("{DLL}.{stamp}.old")))?;
        std::fs::copy(&source, &target)?;
    }

    let (com, _) = hklm().create_subkey(com_key(&our_clsid()))?;
    com.set_value("", &"Oxypad APO")?;
    let (server, _) = com.create_subkey("InprocServer32")?;
    server.set_value("", &target.as_os_str())?;
    server.set_value("ThreadingModel", &"Both")?;
    let (apo, _) = hklm().create_subkey(apo_key(&our_clsid()))?;
    apo.set_value("FriendlyName", &"Oxypad")?;
    apo.set_value("Copyright", &"")?;
    for (name, value) in [
        ("MajorVersion", 1u32),
        ("MinorVersion", 0),
        ("Flags", 0xE),
        ("MinInputConnections", 1),
        ("MaxInputConnections", 1),
        ("MinOutputConnections", 1),
        ("MaxOutputConnections", 1),
        ("MaxInstances", u32::MAX),
        ("NumAPOInterfaces", 1),
    ] {
        apo.set_value(name, &value)?;
    }
    apo.set_value("APOInterface0", &format_guid(guid_u128(&IID_APO)).to_uppercase())?;

    if !unsigned_allowed() {
        let (app, _) = hklm().create_subkey(APP_KEY)?;
        app.set_value(POLICY_BACKUP, &1u32)?;
        hklm().open_subkey_with_flags(AUDIO, KEY_SET_VALUE)?.set_value(PROTECTED, &1u32)?;
    }

    if !uses_us(&mic.id) {
        let (saved, _) = hklm().create_subkey(format!(r"{DEVICES_KEY}\{}", mic.id.to_lowercase()))?;
        for v in [EFFECT, MODES, ORIGINAL_APO] {
            optional(saved.delete_value(v))?;
        }
        for v in [EFFECT, MODES] {
            if let Some(old) = optional(key.get_raw_value(v))? {
                saved.set_raw_value(v, &old)?;
            }
        }
        if let Ok(old) = key.get_value::<String, _>(EFFECT) {
            saved.set_value(ORIGINAL_APO, &old)?;
        }
        if optional(key.get_raw_value(MODES))?.is_none() {
            key.set_value(MODES, &vec![MODE_DEFAULT])?;
        }
        key.set_value(EFFECT, &our_clsid())?;
    }
    println!("installed on {}", mic.name);
    if optional(key.get_value::<u32, _>(DISABLE_FX))? == Some(1) {
        println!("note: audio enhancements are turned off for this microphone in Windows; turn them on in Sound settings");
    }
    restart_audio()
}

pub fn uninstall() -> Result<()> {
    require_admin()?;
    remove(&current())?;
    remove(&renamed_from())?;
    restart_audio()?;
    if install_dir().exists() {
        std::fs::remove_dir_all(install_dir()).ok();
    }
    println!("uninstalled");
    Ok(())
}

fn remove(old: &Identity) -> Result<()> {
    for mic in microphones()?.iter().filter(|m| uses(&m.id, &old.clsid)) {
        let key = fx(&mic.id, KEY_READ | KEY_SET_VALUE)?;
        let saved = optional(hklm().open_subkey(format!(r"{}\Devices\{}", old.app_key, mic.id.to_lowercase())))?;
        for v in [EFFECT, MODES] {
            let old: Option<RegValue> = match &saved {
                Some(s) => optional(s.get_raw_value(v))?,
                None => None,
            };
            match old {
                Some(old) => key.set_raw_value(v, &old)?,
                None => {
                    optional(key.delete_value(v))?;
                }
            }
        }
        println!("restored {}", mic.name);
    }
    if let Some(app) = optional(hklm().open_subkey(old.app_key))? {
        if app.get_value::<u32, _>(old.policy_backup).is_ok() {
            optional(hklm().open_subkey_with_flags(AUDIO, KEY_SET_VALUE)?.delete_value(PROTECTED))?;
            println!("removed {PROTECTED}");
        }
    }
    for k in [com_key(&old.clsid), apo_key(&old.clsid), old.app_key.to_string()] {
        optional(hklm().delete_subkey_all(k))?;
    }
    Ok(())
}

fn restart_audio() -> Result<()> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let ok = Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", "Restart-Service -Name Audiosrv -Force -ErrorAction Stop"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()?
        .success();
    ensure!(ok, "the change was made, but Windows audio could not be restarted; reboot to finish");
    println!("Windows audio restarted");
    Ok(())
}

pub fn run_elevated(arguments: &str) -> Result<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};

    let program = oxypad_link::wide(&std::env::current_exe()?.to_string_lossy());
    let (verb, arguments) = (oxypad_link::wide("runas"), oxypad_link::wide(arguments));
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = program.as_ptr();
        info.lpParameters = arguments.as_ptr();
        if ShellExecuteExW(&mut info) == 0 {
            if GetLastError() == ERROR_CANCELLED {
                bail!("Cancelled");
            }
            return Err(std::io::Error::last_os_error().into());
        }
        ensure!(!info.hProcess.is_null(), "Could not start the installer");
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1;
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        Ok(code == 0)
    }
}

pub fn show_error(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_SETFOREGROUND};
    let (text, title) = (oxypad_link::wide(text), oxypad_link::wide("Oxypad"));
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR | MB_SETFOREGROUND) };
}
