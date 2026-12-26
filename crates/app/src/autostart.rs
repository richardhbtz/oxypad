use anyhow::Result;
use std::io::ErrorKind;
use winreg::enums::*;
use winreg::RegKey;

pub const HIDDEN: &str = "--hidden";

const NAME: &str = "Oxypad";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

pub fn enabled() -> bool {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let listed = user.open_subkey(RUN).and_then(|k| k.get_raw_value(NAME)).is_ok();
    let blocked = user
        .open_subkey(APPROVED)
        .and_then(|k| k.get_raw_value(NAME))
        .is_ok_and(|v| v.bytes.first().is_some_and(|b| b & 1 == 1));
    listed && !blocked
}

pub fn set(on: bool) -> Result<()> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    remove(&user, APPROVED)?;
    if !on {
        return remove(&user, RUN);
    }
    let program = std::env::current_exe()?;
    user.create_subkey(RUN)?.0.set_value(NAME, &format!("\"{}\" {HIDDEN}", program.display()))?;
    Ok(())
}

fn remove(user: &RegKey, key: &str) -> Result<()> {
    match user.open_subkey_with_flags(key, KEY_SET_VALUE).and_then(|k| k.delete_value(NAME)) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}
