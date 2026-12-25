use rtrb::{Consumer, Producer, RingBuffer};
use oxypad_link::{ApoLink, CHUNK_SAMPLES};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

const SLICE: usize = 4096;

struct Segment {
    gen: u32,
    samples: usize,
}

struct Shared {
    link: ApoLink,
    quit: AtomicBool,
}

pub struct Mixer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    samples: Consumer<f32>,
    segments: Consumer<Segment>,
    current: Segment,
    channels: usize,
    voice: f32,
    voice_step: f32,
}

impl Mixer {
    pub fn start(endpoint: u128, rate: u32, channels: u32) -> Option<Mixer> {
        let link = ApoLink::claim(endpoint, rate, channels)?;
        let ch = channels.max(1) as usize;
        let capacity = (rate as usize * ch).max(CHUNK_SAMPLES);
        let (samples_in, samples) = RingBuffer::new(capacity);
        let (segments_in, segments) = RingBuffer::new(capacity / SLICE * 4);
        let shared = Arc::new(Shared { link, quit: AtomicBool::new(false) });
        let mut receiver = Receiver { shared: shared.clone(), samples: samples_in, segments: segments_in, channels: ch };
        let thread = std::thread::Builder::new().name("oxypad-receiver".into()).spawn(move || receiver.run()).ok()?;
        Some(Mixer {
            shared,
            thread: Some(thread),
            samples,
            segments,
            current: Segment { gen: 0, samples: 0 },
            channels: ch,
            voice: 1.0,
            voice_step: 1.0 / (rate.max(1) as f32 * 0.01),
        })
    }

    fn advance(&mut self, gen: u32) -> bool {
        loop {
            if self.current.samples > 0 {
                if self.current.gen == gen {
                    return true;
                }
                if let Ok(stale) = self.samples.read_chunk(self.current.samples) {
                    stale.commit_all();
                }
            }
            match self.segments.pop() {
                Ok(s) => self.current = s,
                Err(_) => {
                    self.current.samples = 0;
                    return false;
                }
            }
        }
    }

    pub fn process(&mut self, out: &mut [f32]) -> bool {
        let shared = self.shared.clone();
        let h = shared.link.header();
        h.heartbeat.fetch_add(1, Relaxed);
        let gen = h.gen.load(Acquire);
        let playing = h.paused.load(Relaxed) == 0 && self.advance(gen);
        if !playing && self.voice == 1.0 {
            return false;
        }
        let gain = h.sound_gain();
        let target = if playing { h.voice_gain().min(1.0) } else { 1.0 };
        for frame in out.chunks_exact_mut(self.channels) {
            self.voice = if self.voice < target {
                (self.voice + self.voice_step).min(target)
            } else {
                (self.voice - self.voice_step).max(target)
            };
            let sound = playing && self.advance(gen);
            for s in frame {
                let mut add = 0.0;
                if sound {
                    add = self.samples.pop().unwrap_or(0.0) * gain;
                    self.current.samples = self.current.samples.saturating_sub(1);
                }
                let add = if add.is_finite() { add } else { 0.0 };
                *s = (*s * self.voice + add).clamp(-1.0, 1.0);
            }
        }
        playing
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        self.shared.quit.store(true, Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Receiver {
    shared: Arc<Shared>,
    samples: Producer<f32>,
    segments: Producer<Segment>,
    channels: usize,
}

impl Receiver {
    fn run(&mut self) {
        let slice = (SLICE / self.channels).max(1) * self.channels;
        let mut chunk = Vec::with_capacity(CHUNK_SAMPLES);
        while !self.shared.quit.load(Acquire) {
            let Some(gen) = self.shared.link.receive(&mut chunk, 50) else { continue };
            let whole = chunk.len() / self.channels * self.channels;
            for part in chunk[..whole].chunks(slice) {
                if !self.push(gen, part) {
                    break;
                }
            }
            self.shared.link.release_chunk();
        }
    }

    fn push(&mut self, gen: u32, part: &[f32]) -> bool {
        loop {
            if self.shared.quit.load(Acquire) || self.shared.link.header().gen.load(Acquire) != gen {
                return false;
            }
            if !self.segments.is_full() {
                if let Ok(room) = self.samples.write_chunk_uninit(part.len()) {
                    room.fill_from_iter(part.iter().copied());
                    let _ = self.segments.push(Segment { gen, samples: part.len() });
                    return true;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
