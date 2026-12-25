use crate::soundlist::Edit;
use anyhow::{bail, Context, Result};
use std::path::Path;
use symphonia::core::{
    audio::SampleBuffer, codecs::CODEC_TYPE_NULL, errors::Error, formats::FormatOptions, io::MediaSourceStream,
    probe::Hint,
};

pub struct Sound {
    pub rate: u32,
    pub frames: Vec<[f32; 2]>,
    pub lufs: Option<f64>,
    pub peak: f32,
    pub volume: f32,
}

impl Sound {
    pub fn decode(path: &Path) -> Result<Sound> {
        let file = std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        let mut hint = Hint::new();
        if let Some(e) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(e);
        }
        let stream = MediaSourceStream::new(Box::new(file), Default::default());
        let options = FormatOptions { enable_gapless: true, ..Default::default() };
        let mut format = symphonia::default::get_probe()
            .format(&hint, stream, &options, &Default::default())
            .with_context(|| format!("unsupported file {}", path.display()))?
            .format;
        let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).context("no audio track")?;
        let id = track.id;
        let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &Default::default())?;
        let (mut rate, mut frames) = (0, Vec::new());
        loop {
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(e.into()),
            };
            if packet.track_id() != id {
                continue;
            }
            let decoded = match decoder.decode(&packet) {
                Ok(d) => d,
                Err(Error::DecodeError(_)) => continue,
                Err(e) => return Err(e.into()),
            };
            let spec = *decoded.spec();
            rate = spec.rate;
            let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
            buf.copy_interleaved_ref(decoded);
            let ch = spec.channels.count().max(1);
            frames.extend(buf.samples().chunks_exact(ch).map(|f| [f[0], f[ch.min(2) - 1]]));
        }
        if frames.is_empty() || rate == 0 {
            bail!("{} contains no audio", path.display());
        }
        let peak = frames.iter().flatten().fold(0f32, |m, s| m.max(s.abs()));
        let lufs = loudness(&frames, rate);
        Ok(Sound { rate, frames, lufs, peak, volume: 1.0 })
    }

    pub fn edited(&self, edit: &Edit) -> Sound {
        let (start, end) = edit.range(self.duration_ms() as u32);
        let frame = |ms: u32| (ms as u64 * self.rate as u64 / 1000) as usize;
        let to = if edit.end_ms == 0 { self.frames.len() } else { frame(end).min(self.frames.len()) };
        let from = frame(start).min(to.saturating_sub(1));
        let part = &self.frames[from..to];
        let ms = 1000.0 / self.rate as f32;
        let length = part.len() as f32 * ms;
        let frames: Vec<_> =
            part.iter().enumerate().map(|(i, f)| f.map(|s| s * edit.envelope(i as f32 * ms, length))).collect();
        let peak = frames.iter().flatten().fold(0f32, |m, s| m.max(s.abs()));
        let lufs = loudness(&frames, self.rate);
        Sound { rate: self.rate, frames, lufs, peak, volume: edit.volume as f32 / 100.0 }
    }

    pub fn layered(&self, gain: f32, under: &Sound, under_gain: f32, from_ms: u64) -> Sound {
        let rest = under.convert(self.rate, 2, from_ms);
        let mut frames: Vec<_> = rest.chunks_exact(2).map(|f| [f[0] * under_gain, f[1] * under_gain]).collect();
        frames.resize(frames.len().max(self.frames.len()), [0.0; 2]);
        for (out, new) in frames.iter_mut().zip(&self.frames) {
            *out = [0, 1].map(|k| out[k] + new[k] * gain);
        }
        for s in frames.iter_mut().flatten() {
            *s = s.clamp(-1.0, 1.0);
        }
        Sound { rate: self.rate, frames, lufs: None, peak: 1.0, volume: 1.0 }
    }

    pub fn duration_ms(&self) -> u64 {
        self.frames.len() as u64 * 1000 / self.rate as u64
    }

    pub fn gain_for(&self, target: Option<f64>) -> f32 {
        let (Some(target), Some(lufs)) = (target, self.lufs) else { return self.volume };
        let gain = 10f64.powf((target - lufs) / 20.0) as f32;
        gain.min(1.0 / self.peak.max(1e-6)).min(10.0) * self.volume
    }

    pub fn convert(&self, rate: u32, channels: usize, from_ms: u64) -> Vec<f32> {
        let step = self.rate as f64 / rate as f64;
        let start = from_ms as f64 * self.rate as f64 / 1000.0;
        let count = ((self.frames.len() as f64 - start) / step).ceil().max(0.0) as usize;
        let last = self.frames.len() as i64 - 1;
        let at = |i: i64| self.frames[i.clamp(0, last) as usize];
        let mut out = Vec::with_capacity(count * channels);
        for n in 0..count {
            let pos = start + n as f64 * step;
            let (i, t) = (pos as i64, pos.fract() as f32);
            let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
            let s = [0, 1].map(|k| hermite(a[k], b[k], c[k], d[k], t));
            match channels {
                1 => out.push((s[0] + s[1]) * 0.5),
                _ => out.extend((0..channels).map(|k| if k < 2 { s[k] } else { 0.0 })),
            }
        }
        out
    }
}

fn hermite(a: f32, b: f32, c: f32, d: f32, t: f32) -> f32 {
    let c1 = (c - a) * 0.5;
    let c2 = a - 2.5 * b + 2.0 * c - 0.5 * d;
    let c3 = (d - a) * 0.5 + (b - c) * 1.5;
    ((c3 * t + c2) * t + c1) * t + b
}

fn loudness(frames: &[[f32; 2]], rate: u32) -> Option<f64> {
    let mut meter = ebur128::EbuR128::new(2, rate, ebur128::Mode::I).ok()?;
    meter.add_frames_f32(frames.as_flattened()).ok()?;
    meter.loudness_global().ok().filter(|l| l.is_finite())
}
