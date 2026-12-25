use crate::player::{Player, Status};
use crate::soundlist::escape;
use anyhow::{bail, Result};
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::*;

pub const PIPE: &str = r"\\.\pipe\oxypad_remote_control";
const OK: &str = "R-200";

fn split(cmd: &str) -> Option<(&str, Vec<String>)> {
    let (name, rest) = cmd.trim().trim_end_matches('\0').split_once('(')?;
    let body = rest.trim_end().strip_suffix(')')?;
    let (mut args, mut cur, mut quoted) = (Vec::new(), String::new(), false);
    for c in body.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => args.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    if !args.is_empty() || !cur.trim().is_empty() {
        args.push(cur);
    }
    Some((name.trim(), args.into_iter().map(|a| a.trim().to_string()).collect()))
}

pub fn handle(p: &mut Player, cmd: &str) -> String {
    let Some((name, args)) = split(cmd) else { return "R-400: Malformed command.".into() };
    let nums: Option<Vec<i64>> = args.iter().map(|a| a.parse().ok()).collect();
    let one = || nums.as_ref().filter(|n| n.len() == 1).map(|n| n[0]);
    let need_one = || "R-400: Expects 1 param.".to_string();
    let count = p.list.len();
    let play = |p: &mut Player, i: Option<usize>, spk: bool, mic: bool| match i {
        Some(i) if i < p.list.len() => match p.play(i, spk, mic) {
            Ok(()) => OK.to_string(),
            Err(e) => format!("R-500: {e:#}"),
        },
        _ => "R-204".to_string(),
    };
    match name {
        "DoPlaySound" => {
            let flag = |s: &String| matches!(s.to_ascii_lowercase().as_str(), "true" | "1");
            let index = args.first().and_then(|a| a.parse::<usize>().ok()).and_then(|i| i.checked_sub(1));
            match args.len() {
                1 => play(p, index, true, true),
                3 => play(p, index, flag(&args[1]), flag(&args[2])),
                _ => "R-400: Expects 1 or 3 params.".into(),
            }
        }
        "DoPlayNextSound" => play(p, Some(p.index().map_or(0, |i| i + 1)), true, true),
        "DoPlayPreviousSound" => play(p, p.index().and_then(|i| i.checked_sub(1)), true, true),
        "DoPlayCurrentSoundAgain" => play(p, p.index(), true, true),
        "DoPlayPreviouslyPlayedSound" => play(p, p.previous(), true, true),
        "DoPlayRandomSound" => {
            let nanos = std::time::SystemTime::UNIX_EPOCH.elapsed().map_or(0, |d| d.subsec_nanos() / 100);
            play(p, (nanos as usize).checked_rem(count), true, true)
        }
        "DoStopSound" => {
            p.stop();
            OK.into()
        }
        "DoTogglePause" => {
            p.toggle_pause();
            OK.into()
        }
        "DoSeekMs" => match one() {
            Some(ms) => {
                p.seek(ms.max(0) as u64);
                OK.into()
            }
            None => need_one(),
        },
        "DoJumpMs" => match one() {
            Some(ms) => {
                p.seek((p.position_ms() as i64).saturating_add(ms).max(0) as u64);
                OK.into()
            }
            None => need_one(),
        },
        "SetVolume" => match one() {
            Some(v @ 0..=100) => {
                p.set_volume(v as u32, p.muted());
                OK.into()
            }
            Some(_) => "R-400: Volume must be between 0 and 100.".into(),
            None => need_one(),
        },
        "DoToggleMute" => {
            p.set_volume(p.volume(), !p.muted());
            OK.into()
        }
        "GetVolume" => p.volume().to_string(),
        "IsMuted" => (p.muted() as u8).to_string(),
        "IsAlive" => OK.into(),
        "GetPlayStatus" => match p.status() {
            Status::Stopped => "STOPPED",
            Status::Playing => "PLAYING",
            Status::Paused => "PAUSED",
        }
        .into(),
        "GetPlaybackPositionInMs" => p.position_ms().to_string(),
        "GetPlaybackDurationInMs" => p.duration_ms().to_string(),
        "GetSoundFileCount" => count.to_string(),
        "GetVersion" => env!("CARGO_PKG_VERSION").into(),
        "GetSoundlist" => {
            let mut xml = String::from("<Soundlist>");
            for (i, e) in p.list.iter().enumerate() {
                xml += &format!(
                    "<Sound index=\"{}\" url=\"{}\" artist=\"{}\" title=\"{}\" duration=\"{}\"/>",
                    i + 1,
                    escape(&e.path.to_string_lossy()),
                    escape(&e.artist),
                    escape(&e.title),
                    escape(&e.duration)
                );
            }
            xml + "</Soundlist>"
        }
        _ => "R-404: Command not found.".into(),
    }
}

pub fn serve(player: Arc<Mutex<Player>>) -> Result<()> {
    let first = create(true)?;
    std::thread::spawn(move || {
        let mut next = Ok(first);
        loop {
            let mut client = match next {
                Ok(p) => p,
                Err(e) => return eprintln!("remote control stopped: {e:#}"),
            };
            let connected = unsafe { ConnectNamedPipe(client.as_raw_handle(), std::ptr::null_mut()) } != 0
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            next = create(false);
            if !connected {
                continue;
            }
            let player = player.clone();
            std::thread::spawn(move || {
                let mut buf = vec![0; 0x10000];
                while let Ok(n @ 1..) = client.read(&mut buf) {
                    let reply = handle(&mut player.lock().unwrap(), &String::from_utf8_lossy(&buf[..n]));
                    if client.write_all(reply.as_bytes()).is_err() {
                        break;
                    }
                }
            });
        }
    });
    Ok(())
}

fn create(first: bool) -> Result<File> {
    let flags = PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
    let h = unsafe {
        CreateNamedPipeW(
            oxypad_link::wide(PIPE).as_ptr(),
            flags,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            0x40000,
            0x40000,
            0,
            std::ptr::null(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        bail!("cannot create {PIPE} (is oxypad already running?): {}", std::io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_handle(h) })
}

pub fn send(cmd: &str) -> Result<String> {
    let Ok(mut pipe) = File::options().read(true).write(true).open(PIPE) else {
        bail!("oxypad is not running; start it with `oxypad run`");
    };
    pipe.write_all(cmd.as_bytes())?;
    let mut buf = vec![0; 0x100000];
    let n = pipe.read(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf[..n]).into_owned())
}
