use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub artist: String,
    pub title: String,
    pub duration: String,
    pub hotkey: Option<(u32, u32)>,
    pub edit: Edit,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Edit {
    pub start_ms: u32,
    pub end_ms: u32,
    pub fade_in_ms: u32,
    pub fade_out_ms: u32,
    pub volume: u32,
}

impl Entry {
    pub fn name(&self) -> String {
        match self.artist.is_empty() {
            true => self.title.clone(),
            false => format!("{} - {}", self.artist, self.title),
        }
    }
}

impl Default for Edit {
    fn default() -> Edit {
        Edit { start_ms: 0, end_ms: 0, fade_in_ms: 0, fade_out_ms: 0, volume: 100 }
    }
}

impl Edit {
    pub fn range(&self, length: u32) -> (u32, u32) {
        let end = if self.end_ms == 0 { length } else { self.end_ms.min(length) };
        (self.start_ms.min(end), end)
    }

    pub fn envelope(&self, at: f32, length: f32) -> f32 {
        let ramp = |t: f32, fade: u32| if fade == 0 { 1.0 } else { (t / fade as f32).clamp(0.0, 1.0) };
        ramp(at, self.fade_in_ms) * ramp(length - at, self.fade_out_ms)
    }
}

pub fn soundpad_path() -> Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("APPDATA").context("APPDATA is not set")?).join(r"Leppsoft\soundlist.spl"))
}

pub fn own_path() -> Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("USERPROFILE").context("USERPROFILE is not set")?).join(r".oxypad\soundlist.spl"))
}

pub fn save(path: &Path, list: &[Entry]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, to_xml(list))?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn to_xml(list: &[Entry]) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Soundlist>\n");
    for e in list {
        xml += &format!(
            "  <Sound url=\"{}\" artist=\"{}\" title=\"{}\" duration=\"{}\"",
            escape(&e.path.to_string_lossy()),
            escape(&e.artist),
            escape(&e.title),
            escape(&e.duration)
        );
        if let Some((key, mods)) = e.hotkey {
            xml += &format!(" keyModifiers=\"{mods}\" key=\"{key}\"");
        }
        let plain = Edit::default();
        for (name, value, default) in [
            ("clipStart", e.edit.start_ms, plain.start_ms),
            ("clipEnd", e.edit.end_ms, plain.end_ms),
            ("fadeIn", e.edit.fade_in_ms, plain.fade_in_ms),
            ("fadeOut", e.edit.fade_out_ms, plain.fade_out_ms),
            ("clipVolume", e.edit.volume, plain.volume),
        ] {
            if value != default {
                xml += &format!(" {name}=\"{value}\"");
            }
        }
        xml += "/>\n";
    }
    xml + "</Soundlist>\n"
}

pub fn load(path: &Path) -> Result<Vec<Entry>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    parse(&text).with_context(|| format!("{} is not a sound list", path.display()))
}

pub fn parse(xml: &str) -> Result<Vec<Entry>> {
    let doc = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}'))?;
    let root = doc.root_element();
    anyhow::ensure!(root.has_tag_name("Soundlist"), "root element is <{}>", root.tag_name().name());
    Ok(root
        .children()
        .filter(|n| n.has_tag_name("Sound"))
        .map(|n| {
            let text = |a| n.attribute(a).unwrap_or_default().to_string();
            let num = |a| n.attribute(a).and_then(|v| v.parse::<u32>().ok());
            Entry {
                path: text("url").into(),
                artist: text("artist"),
                title: text("title"),
                duration: text("duration"),
                hotkey: num("key").filter(|&k| k != 0).map(|k| (k, num("keyModifiers").unwrap_or(0))),
                edit: Edit {
                    start_ms: num("clipStart").unwrap_or(0),
                    end_ms: num("clipEnd").unwrap_or(0),
                    fade_in_ms: num("fadeIn").unwrap_or(0),
                    fade_out_ms: num("fadeOut").unwrap_or(0),
                    volume: num("clipVolume").unwrap_or(100),
                },
            }
        })
        .collect())
}

pub fn hotkey_name((key, mods): (u32, u32)) -> String {
    let mut s = String::new();
    for (bit, name) in [(2, "Ctrl+"), (1, "Alt+"), (4, "Shift+"), (8, "Win+")] {
        if mods & bit != 0 {
            s += name;
        }
    }
    match key {
        0x08 => s += "Backspace",
        0x30..=0x39 | 0x41..=0x5A => s.push(key as u8 as char),
        0x60..=0x69 => s += &format!("Num{}", key - 0x60),
        0x70..=0x87 => s += &format!("F{}", key - 0x6F),
        0x0D => s += "Enter",
        0x09 => s += "Tab",
        0x13 => s += "Pause",
        0x20 => s += "Space",
        0x21 => s += "PgUp",
        0x22 => s += "PgDn",
        0x23 => s += "End",
        0x24 => s += "Home",
        0x25 => s += "Left",
        0x26 => s += "Up",
        0x27 => s += "Right",
        0x28 => s += "Down",
        0x2D => s += "Insert",
        0x2E => s += "Delete",
        0x6A => s += "Num*",
        0x6B => s += "Num+",
        0x6D => s += "Num-",
        0x6E => s += "Num.",
        0x6F => s += "Num/",
        _ => {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_CHAR};
            match char::from_u32(unsafe { MapVirtualKeyW(key, MAPVK_VK_TO_CHAR) } & 0x7FFF_FFFF) {
                Some(c) if c > ' ' => s.push(c),
                _ => s += &format!("VK{key:#04x}"),
            }
        }
    }
    s
}
