use anyhow::{bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Voice {
    data: Arc<Vec<f32>>,
    pos: usize,
    paused: bool,
    gain: f32,
}

#[derive(Clone)]
pub struct Speaker {
    voice: Arc<Mutex<Voice>>,
    pub rate: u32,
    pub channels: usize,
}

impl Speaker {
    pub fn open() -> Result<(Speaker, cpal::Stream)> {
        let device = cpal::default_host().default_output_device().context("no output device")?;
        let config = device.default_output_config()?;
        if config.sample_format() != cpal::SampleFormat::F32 {
            bail!("output format {} is not supported", config.sample_format());
        }
        let voice = Arc::new(Mutex::new(Voice::default()));
        let v = voice.clone();
        let stream = device.build_output_stream(
            &config.config(),
            move |out: &mut [f32], _: &_| {
                out.fill(0.0);
                let Ok(mut v) = v.try_lock() else { return };
                if v.paused {
                    return;
                }
                let n = out.len().min(v.data.len() - v.pos);
                for (o, s) in out.iter_mut().zip(&v.data[v.pos..v.pos + n]) {
                    *o = (s * v.gain).clamp(-1.0, 1.0);
                }
                v.pos += n;
            },
            |e| eprintln!("speaker error: {e}"),
            None,
        )?;
        stream.play()?;
        Ok((Speaker { voice, rate: config.sample_rate().0, channels: config.channels() as usize }, stream))
    }

    pub fn play(&self, data: Vec<f32>, gain: f32, paused: bool) {
        let new = Voice { data: Arc::new(data), pos: 0, paused, gain };
        let old = std::mem::replace(&mut *self.voice.lock().unwrap(), new);
        drop(old);
    }
    pub fn pause(&self, on: bool) {
        self.voice.lock().unwrap().paused = on;
    }
    pub fn set_gain(&self, gain: f32) {
        self.voice.lock().unwrap().gain = gain;
    }
}
