use crate::soundlist::{Edit, Entry};
use crate::{sound::Sound, speaker::Speaker};
use anyhow::{Context, Result};
use oxypad_link::{HostLink, SendError};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{atomic::Ordering::Relaxed, Arc};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Stopped,
    Playing,
    Paused,
}

struct Current {
    sound: Arc<Sound>,
    gain: f32,
    to_speakers: bool,
    to_mic: bool,
    base_ms: u64,
    since: Option<Instant>,
}

pub struct Player {
    pub list: Vec<Entry>,
    speaker: Option<Speaker>,
    target_lufs: Option<f64>,
    voice_gain: f32,
    cache: HashMap<(PathBuf, Edit), Arc<Sound>>,
    links: Vec<Arc<HostLink>>,
    current: Option<Current>,
    index: Option<usize>,
    previous: Option<usize>,
    volume: u32,
    muted: bool,
    overlap: bool,
}

impl Player {
    pub fn new(list: Vec<Entry>, speaker: Option<Speaker>, target_lufs: Option<f64>, voice_gain: f32) -> Player {
        Player {
            list,
            speaker,
            target_lufs,
            voice_gain,
            cache: HashMap::new(),
            links: Vec::new(),
            current: None,
            index: None,
            previous: None,
            volume: 100,
            muted: false,
            overlap: false,
        }
    }

    pub fn play(&mut self, index: usize, to_speakers: bool, to_mic: bool) -> Result<()> {
        let entry = self.list.get(index).context("no such sound")?;
        let sound = match self.cache.get(&(entry.path.clone(), entry.edit.clone())) {
            Some(s) => s.clone(),
            None => {
                let mut s = Sound::decode(&entry.path)?;
                if entry.edit != Edit::default() {
                    s = s.edited(&entry.edit);
                }
                let s = Arc::new(s);
                self.cache.retain(|(path, _), _| *path != entry.path);
                self.cache.insert((entry.path.clone(), entry.edit.clone()), s.clone());
                s
            }
        };
        if self.index != Some(index) {
            self.previous = self.index.replace(index);
        }
        let same_outputs = self.current.as_ref().is_some_and(|c| (c.to_speakers, c.to_mic) == (to_speakers, to_mic));
        match self.overlap && same_outputs && self.status() == Status::Playing {
            true => self.layer(sound, to_speakers, to_mic),
            false => self.begin(sound, to_speakers, to_mic),
        }
        Ok(())
    }

    pub fn remove(&mut self, index: usize) {
        if index >= self.list.len() {
            return;
        }
        if self.index == Some(index) {
            self.stop();
        }
        let entry = self.list.remove(index);
        if !self.list.iter().any(|e| e.path == entry.path) {
            self.cache.retain(|(path, _), _| *path != entry.path);
        }
        for i in [&mut self.index, &mut self.previous] {
            *i = i.filter(|&n| n != index).map(|n| if n > index { n - 1 } else { n });
        }
    }

    pub fn set_speaker(&mut self, speaker: Speaker) {
        self.stop();
        self.speaker = Some(speaker);
    }

    pub fn set_overlap(&mut self, on: bool) {
        self.overlap = on;
    }

    fn layer(&mut self, sound: Arc<Sound>, to_speakers: bool, to_mic: bool) {
        let position = self.position_ms();
        let Some(c) = &self.current else { return };
        let mixed = sound.layered(sound.gain_for(self.target_lufs), &c.sound, c.gain, position);
        self.begin_at(Arc::new(mixed), 1.0, to_speakers, to_mic);
    }

    pub fn preview(&mut self, clip: Arc<Sound>) {
        self.index = None;
        self.begin(clip, true, false);
    }

    fn begin(&mut self, sound: Arc<Sound>, to_speakers: bool, to_mic: bool) {
        let gain = sound.gain_for(self.target_lufs);
        self.begin_at(sound, gain, to_speakers, to_mic);
    }

    fn begin_at(&mut self, sound: Arc<Sound>, gain: f32, to_speakers: bool, to_mic: bool) {
        self.current = Some(Current { sound, gain, to_speakers, to_mic, base_ms: 0, since: Some(Instant::now()) });
        self.start();
    }

    fn start(&mut self) {
        self.silence();
        let level = self.level();
        let Some(c) = &self.current else { return };
        let paused = c.since.is_none();
        if c.to_mic {
            self.links = HostLink::open_all().into_iter().map(Arc::new).collect();
            for link in &self.links {
                let gen = link.next_gen();
                link.header().set_gains(level * c.gain, self.voice_gain);
                link.header().paused.store(paused as u32, Relaxed);
                let (link, sound, from) = (link.clone(), c.sound.clone(), c.base_ms);
                std::thread::spawn(move || {
                    let h = link.header();
                    let data = sound.convert(h.rate.load(Relaxed), h.channels.load(Relaxed) as usize, from);
                    if let Err(e @ (SendError::Gone | SendError::Idle)) = link.send(gen, &data) {
                        eprintln!("microphone upload ended: {e:?}");
                    }
                });
            }
        }
        if let (true, Some(s)) = (c.to_speakers, &self.speaker) {
            s.play(c.sound.convert(s.rate, s.channels, c.base_ms), level * c.gain, paused);
        }
        if let Some(c) = &mut self.current {
            if c.since.is_some() {
                c.since = Some(Instant::now());
            }
        }
    }

    fn silence(&mut self) {
        for l in self.links.drain(..) {
            l.next_gen();
            l.header().paused.store(0, Relaxed);
        }
        if let Some(s) = &self.speaker {
            s.play(Vec::new(), 0.0, false);
        }
    }

    pub fn stop(&mut self) {
        self.silence();
        self.current = None;
    }

    pub fn toggle_pause(&mut self) {
        let status = self.status();
        let pos = self.position_ms();
        let Some(c) = self.current.as_mut().filter(|_| status != Status::Stopped) else { return };
        let pause = status == Status::Playing;
        c.base_ms = pos;
        c.since = (!pause).then(Instant::now);
        for l in &self.links {
            l.header().paused.store(pause as u32, Relaxed);
        }
        if let Some(s) = &self.speaker {
            s.pause(pause);
        }
    }

    pub fn seek(&mut self, ms: u64) {
        if self.status() == Status::Stopped {
            return;
        }
        if let Some(c) = &mut self.current {
            c.base_ms = ms.min(c.sound.duration_ms());
        }
        self.start();
    }

    pub fn status(&self) -> Status {
        match &self.current {
            Some(c) if c.since.is_none() => Status::Paused,
            Some(c) if self.position_ms() < c.sound.duration_ms() => Status::Playing,
            _ => Status::Stopped,
        }
    }

    pub fn position_ms(&self) -> u64 {
        self.current.as_ref().map_or(0, |c| {
            let run = c.since.map_or(0, |s| s.elapsed().as_millis() as u64);
            (c.base_ms + run).min(c.sound.duration_ms())
        })
    }
    pub fn duration_ms(&self) -> u64 {
        self.current.as_ref().map_or(0, |c| c.sound.duration_ms())
    }
    pub fn index(&self) -> Option<usize> {
        self.index
    }
    pub fn previous(&self) -> Option<usize> {
        self.previous
    }
    pub fn mic_links(&self) -> usize {
        self.links.len()
    }

    fn level(&self) -> f32 {
        if self.muted { 0.0 } else { self.volume as f32 / 100.0 }
    }
    pub fn volume(&self) -> u32 {
        self.volume
    }
    pub fn muted(&self) -> bool {
        self.muted
    }
    pub fn set_volume(&mut self, percent: u32, muted: bool) {
        self.volume = percent.min(100);
        self.muted = muted;
        let Some(gain) = self.current.as_ref().map(|c| c.gain * self.level()) else { return };
        for l in &self.links {
            l.header().set_gains(gain, self.voice_gain);
        }
        if let Some(s) = &self.speaker {
            s.set_gain(gain);
        }
    }
}
