use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use oxypad::player::{Player, Status};
use oxypad::{hotkeys, install, remote, sound, soundlist, speaker};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Parser)]
#[command(about = "Soundboard that plays into your real microphone.")]
#[command(version)]
struct Cli {
    #[arg(help = "Sound list to use [default: Soundpad's own list]", long, global = true)]
    soundlist: Option<PathBuf>,
    #[arg(help = "Loudness every sound is brought to, in LUFS", long, global = true, default_value_t = -18.0, allow_hyphen_values = true)]
    lufs: f64,
    #[arg(help = "Play files at their original loudness", long, global = true)]
    no_normalize: bool,
    #[arg(help = "Your voice level while a sound plays, 0 to 100", long, global = true, default_value_t = 100, value_parser = clap::value_parser!(u32).range(0..=100))]
    voice: u32,
    #[arg(help = "Sound volume, 0 to 100", long, global = true, default_value_t = 100, value_parser = clap::value_parser!(u32).range(0..=100))]
    volume: u32,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    #[command(about = "Show the sound list with hotkeys")]
    List,
    #[command(about = "Decode every sound and report problems")]
    Check,
    #[command(about = "Play one sound (list number or file) and exit")]
    Play { sound: String },
    #[command(about = "Listen for hotkeys and remote commands")]
    Run,
    #[command(about = "Send a command to a running oxypad, e.g. \"DoPlaySound(1)\"")]
    Send { command: String },
    #[command(about = "Show installation state")]
    Status,
    #[command(about = "Install the microphone effect (administrator)")]
    Install {
        #[arg(help = "Part of the microphone's name", long)]
        mic: String,
        #[arg(help = "Let Windows load unsigned audio effects, if it does not already", long)]
        allow_unsigned: bool,
    },
    #[command(about = "Remove the effect and restore the previous settings (administrator)")]
    Uninstall,
    #[command(about = "Restart the Windows audio service; interrupts all sound (administrator)")]
    RestartAudio,
}

use hotkeys::STOP_KEY;
const STOP_ID: i32 = 0;

fn main() -> Result<()> {
    let cli = Cli::parse();
    let load = || {
        let path = match &cli.soundlist {
            Some(p) => p.clone(),
            None => soundlist::soundpad_path()?,
        };
        soundlist::load(&path)
    };
    let make_player = |list| {
        let (speaker, stream) = match speaker::Speaker::open() {
            Ok((a, b)) => (Some(a), Some(b)),
            Err(e) => {
                eprintln!("no speaker playback: {e:#}");
                (None, None)
            }
        };
        let target = (!cli.no_normalize).then_some(cli.lufs);
        let mut p = Player::new(list, speaker, target, cli.voice as f32 / 100.0);
        p.set_volume(cli.volume, false);
        (p, stream)
    };
    match &cli.command {
        Cmd::List => {
            for (i, e) in load()?.iter().enumerate() {
                let key = e.hotkey.map(soundlist::hotkey_name).unwrap_or_default();
                println!("{:>3}  {:<14} {:>6}  {}", i + 1, key, e.duration, e.title);
            }
        }
        Cmd::Check => {
            let mut bad = 0;
            for (i, e) in load()?.iter().enumerate() {
                match sound::Sound::decode(&e.path) {
                    Ok(s) => println!(
                        "{:>3}  ok  {:>6} ms  {} Hz  {:>6} LUFS  {}",
                        i + 1,
                        s.duration_ms(),
                        s.rate,
                        s.lufs.map_or("-".into(), |l| format!("{l:.1}")),
                        e.title
                    ),
                    Err(err) => {
                        bad += 1;
                        println!("{:>3}  FAILED  {err:#}", i + 1);
                    }
                }
            }
            anyhow::ensure!(bad == 0, "{bad} sound(s) cannot be played");
        }
        Cmd::Play { sound } => {
            anyhow::ensure!(remote::send("IsAlive()").is_err(), "oxypad is running; use `oxypad send \"DoPlaySound(n)\"`");
            let (list, index) = match sound.parse::<usize>() {
                Ok(n) => (load()?, n.checked_sub(1).context("sounds are numbered from 1")?),
                Err(_) => (vec![soundlist::Entry { path: sound.into(), ..Default::default() }], 0),
            };
            let (mut p, _stream) = make_player(list);
            p.play(index, true, true)?;
            println!("playing to speakers and {} microphone link(s)", p.mic_links());
            while p.status() != Status::Stopped {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(300));
            p.stop();
        }
        Cmd::Run => {
            let list = load()?;
            let mut keys: Vec<_> =
                list.iter().enumerate().filter_map(|(i, e)| Some((i as i32 + 1, e.hotkey?))).collect();
            for (id, key) in &keys {
                println!("  {:<22} {}", soundlist::hotkey_name(*key), list[*id as usize - 1].title);
            }
            println!("  {:<22} stop", soundlist::hotkey_name(STOP_KEY));
            println!("Ctrl+C in this window quits.");
            keys.push((STOP_ID, STOP_KEY));
            let (p, _stream) = make_player(list);
            let player = Arc::new(Mutex::new(p));
            remote::serve(player.clone())?;
            let ids = keys.clone();
            let hotkeys = hotkeys::Hotkeys::start(move |key| {
                let Some(&(id, _)) = ids.iter().find(|(_, k)| *k == key) else { return };
                let mut p = player.lock().unwrap();
                if id == STOP_ID {
                    return p.stop();
                }
                match p.play(id as usize - 1, true, true) {
                    Ok(()) if p.mic_links() == 0 => eprintln!("speakers only: no program is using the microphone, or the effect is not loaded"),
                    Ok(()) => {}
                    Err(e) => eprintln!("{e:#}"),
                }
            });
            for key in hotkeys.set(keys.iter().map(|(_, k)| *k).collect()) {
                eprintln!("hotkey {} is taken by another program", soundlist::hotkey_name(key));
            }
            loop {
                std::thread::park();
            }
        }
        Cmd::Send { command } => println!("{}", remote::send(command)?),
        Cmd::Status => install::status()?,
        Cmd::Install { mic, allow_unsigned } => install::install(mic, *allow_unsigned)?,
        Cmd::Uninstall => install::uninstall()?,
        Cmd::RestartAudio => install::restart_audio()?,
    }
    Ok(())
}
