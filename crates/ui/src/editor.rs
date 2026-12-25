use crate::name::Name;
use crate::widgets::px;
use crate::{clock, Capture, Drag, Oxypad, Track, EXTENSIONS};
use oxypad::hotkeys::Key;
use gpui::{
    canvas, div, fill, point, prelude::*, rgb, rgba, size, Bounds, Context, FontWeight, KeyDownEvent, MouseButton,
    MouseDownEvent, Pixels, Point,
};
use oxypad::player::Status;
use oxypad::sound::Sound;
use oxypad::soundlist::{Edit, Entry};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

const PEAKS: usize = 600;
const MAX_FADE_MS: u32 = 3000;
const MAX_VOLUME: u32 = 200;
const SHORTEST_MS: u32 = 50;

pub struct Editor {
    pub name: Name,
    entry: Entry,
    index: Option<usize>,
    original: Option<Arc<Sound>>,
    failed: bool,
    peaks: Rc<Vec<f32>>,
    pub previewing: bool,
    wave: Track,
    volume: Track,
    fade_in: Track,
    fade_out: Track,
}

impl Editor {
    fn length(&self) -> u32 {
        self.original.as_ref().map_or(0, |s| s.duration_ms() as u32)
    }
    fn range(&self) -> (u32, u32) {
        self.entry.edit.range(self.length())
    }

    pub fn set_hotkey(&mut self, key: Option<Key>) {
        self.entry.hotkey = key;
    }

    pub fn drag_to(&mut self, drag: Drag, at: Point<Pixels>) {
        let length = self.length();
        let (start, end) = self.range();
        let at_ms = (self.wave.fraction(at) * length as f32) as u32;
        let edit = &mut self.entry.edit;
        match drag {
            Drag::ClipStart => edit.start_ms = at_ms.min(end.saturating_sub(SHORTEST_MS)),
            Drag::ClipEnd => {
                let end = at_ms.max(start + SHORTEST_MS);
                edit.end_ms = if end >= length { 0 } else { end };
            }
            Drag::ClipVolume => edit.volume = (self.volume.fraction(at) * MAX_VOLUME as f32).round() as u32,
            Drag::FadeIn => edit.fade_in_ms = (self.fade_in.fraction(at) * MAX_FADE_MS as f32) as u32,
            Drag::FadeOut => edit.fade_out_ms = (self.fade_out.fraction(at) * MAX_FADE_MS as f32) as u32,
            Drag::Name => self.name.drag_to(at),
            Drag::Seek | Drag::Volume => {}
        }
    }
}

fn peaks(sound: &Sound) -> Vec<f32> {
    let count = sound.frames.len();
    let peak = sound.peak.max(1e-6);
    (0..PEAKS)
        .map(|i| {
            let from = i * count / PEAKS;
            let to = ((i + 1) * count / PEAKS).max(from + 1).min(count);
            sound.frames[from..to].iter().flatten().fold(0f32, |m, s| m.max(s.abs())) / peak
        })
        .collect()
}

impl Oxypad {
    pub fn add(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let supported = |p: &&PathBuf| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&&*e.to_ascii_lowercase()))
        };
        let before = self.queue.len();
        self.queue.extend(paths.iter().filter(supported).cloned());
        if self.queue.len() == before && !paths.is_empty() {
            *self.message.lock().unwrap() = "Unsupported file".into();
        }
        if self.editor.is_none() {
            self.next_clip(cx);
        }
        cx.notify();
    }

    fn next_clip(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        if let Some(path) = self.queue.pop_front() {
            self.open_editor(new_entry(path), None, cx);
        }
    }

    pub fn edit(&mut self, index: usize, cx: &mut Context<Self>) {
        let entry = self.player().list.get(index).cloned();
        if let Some(entry) = entry {
            self.open_editor(entry, Some(index), cx);
        }
    }

    fn open_editor(&mut self, entry: Entry, index: Option<usize>, cx: &mut Context<Self>) {
        let path = entry.path.clone();
        self.editor = Some(Editor {
            name: Name::new(entry.name()),
            entry,
            index,
            original: None,
            failed: false,
            peaks: Rc::default(),
            previewing: false,
            wave: Track::default(),
            volume: Track::default(),
            fade_in: Track::default(),
            fade_out: Track::default(),
        });
        let file = path.clone();
        let decoded = cx.background_executor().spawn(async move {
            let sound = Sound::decode(&file).ok()?;
            let peaks = peaks(&sound);
            Some((Arc::new(sound), peaks))
        });
        cx.spawn(async move |this, cx| {
            let decoded = decoded.await;
            let _ = this.update(cx, |this, cx| {
                let Some(e) = this.editor.as_mut().filter(|e| e.entry.path == path) else { return };
                match decoded {
                    Some((sound, peaks)) => {
                        e.original = Some(sound);
                        e.peaks = Rc::new(peaks);
                    }
                    None => e.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_clip(&mut self, keep: bool, cx: &mut Context<Self>) {
        if keep && self.editor.as_ref().is_some_and(|e| e.original.is_none() && !e.failed) {
            return;
        }
        self.stop_preview();
        self.cancel_capture();
        let Some(editor) = self.editor.take() else { return };
        if keep && editor.original.is_some() {
            let (start, end) = editor.range();
            let mut entry = editor.entry;
            if let Some(name) = editor.name.changed() {
                entry.artist.clear();
                entry.title = if name.is_empty() { file_name(&entry.path) } else { name.to_string() };
            }
            entry.duration = clock((end - start) as u64);
            if entry.hotkey.is_some() {
                self.assign_hotkey(usize::MAX, entry.hotkey);
            }
            {
                let mut p = self.player();
                match editor.index {
                    Some(i) if i < p.list.len() => p.list[i] = entry,
                    _ => p.list.push(entry),
                }
            }
            if editor.index.is_none() {
                let last = self.player().list.len() - 1;
                self.selected = last;
            }
            self.save();
        }
        self.next_clip(cx);
        cx.notify();
    }

    fn add_all(&mut self, cx: &mut Context<Self>) {
        let mut rest: Vec<PathBuf> = self.queue.drain(..).collect();
        let loading = self.editor.as_ref().filter(|e| e.original.is_none() && !e.failed);
        let unread = loading.map(|e| e.entry.path.clone());
        self.finish_clip(unread.is_none(), cx);
        rest.splice(0..0, unread);
        self.player().list.extend(rest.iter().cloned().map(new_entry));
        self.save();
        let lengths = cx.background_executor().spawn(async move {
            let length = |p: PathBuf| Sound::decode(&p).ok().map(|s| (p, clock(s.duration_ms())));
            rest.into_iter().filter_map(length).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let lengths = lengths.await;
            let _ = this.update(cx, |this, _| {
                for e in this.player().list.iter_mut().filter(|e| e.duration.is_empty()) {
                    if let Some((_, length)) = lengths.iter().find(|(p, _)| *p == e.path) {
                        e.duration = length.clone();
                    }
                }
                this.save();
            });
        })
        .detach();
    }

    pub fn preview(&mut self) {
        let Some(e) = &mut self.editor else { return };
        let Some(sound) = &e.original else { return };
        let clip = Arc::new(sound.edited(&e.entry.edit));
        e.previewing = true;
        self.player().preview(clip);
    }

    fn stop_preview(&mut self) {
        if let Some(e) = self.editor.as_mut().filter(|e| e.previewing) {
            e.previewing = false;
            self.player().stop();
        }
    }

    fn toggle_preview(&mut self) {
        match self.editor.as_ref().is_some_and(|e| e.previewing) {
            true => self.stop_preview(),
            false => self.preview(),
        }
    }

    pub fn editor_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.name_key(e, cx) {
            return;
        }
        match e.keystroke.key.as_str() {
            "enter" => self.finish_clip(true, cx),
            "escape" => self.finish_clip(false, cx),
            "space" => self.toggle_preview(),
            _ => return,
        }
        cx.notify();
    }

    pub fn editor_view(&self, e: &Editor, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let edit = &e.entry.edit;
        let length = e.length();
        let (start, end) = e.range();
        let ready = e.original.is_some();
        let playhead = {
            let p = self.player();
            (e.previewing && p.index().is_none() && p.status() != Status::Stopped)
                .then(|| start as f32 + p.position_ms() as f32)
        };
        let seconds = |ms: u32| format!("{:.2}s", ms as f32 / 1000.0);
        let control = |name: &'static str, value: String, track: &Track, at: f32, drag: Drag, cx: &mut Context<Self>| {
            div()
                .flex_1()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_size(px(12.))
                        .text_color(rgb(t.dim))
                        .child(name)
                        .child(value),
                )
                .child(t.slider(track, at).on_mouse_down(MouseButton::Left, self.start_drag(drag, cx)))
        };
        let button = |id: &'static str, label: String, primary: bool| {
            let (back, text) = if primary { (t.accent, t.on_accent) } else { (t.raised, t.text) };
            div()
                .id(id)
                .px_4()
                .h(px(32.))
                .flex()
                .items_center()
                .rounded_lg()
                .cursor_pointer()
                .bg(rgb(back))
                .text_color(rgb(text))
                .font_weight(FontWeight::MEDIUM)
                .hover(|s| s.opacity(0.85))
                .child(label)
        };
        let fade = |ms: u32| ms as f32 / MAX_FADE_MS as f32;
        let status = match (ready, e.failed) {
            (true, _) => format!("{} - {}   ({})", seconds(start), seconds(end), seconds(end - start)),
            (_, true) => "Can't read this file".into(),
            _ => "Loading...".into(),
        };
        let wave = self.waveform(e, length, playhead).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, m: &MouseDownEvent, _, cx| {
                let Some(e) = this.editor.as_ref().filter(|e| e.original.is_some()) else { return };
                let at = e.wave.fraction(m.position) * length as f32;
                let drag = match (at - start as f32).abs() <= (at - end as f32).abs() {
                    true => Drag::ClipStart,
                    false => Drag::ClipEnd,
                };
                this.drag = Some(drag);
                this.drag_to(m.position);
                cx.notify();
            }),
        );
        let waiting = self.queue.len();
        let card = div()
            .w(px(620.))
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .rounded_xl()
            .bg(rgb(t.background))
            .border_1()
            .border_color(rgb(t.border))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(self.name_field(&e.name, ready, cx))
                    .child(div().flex_none().text_color(rgb(t.dim)).child(status)),
            )
            .child(wave)
            .child(
                div()
                    .flex()
                    .gap_5()
                    .child(control(
                        "Volume",
                        format!("{}%", edit.volume),
                        &e.volume,
                        edit.volume as f32 / MAX_VOLUME as f32,
                        Drag::ClipVolume,
                        cx,
                    ))
                    .child(control("Fade in", seconds(edit.fade_in_ms), &e.fade_in, fade(edit.fade_in_ms), Drag::FadeIn, cx))
                    .child(control(
                        "Fade out",
                        seconds(edit.fade_out_ms),
                        &e.fade_out,
                        fade(edit.fade_out_ms),
                        Drag::FadeOut,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        t.button("preview")
                            .size(px(38.))
                            .bg(rgb(t.accent))
                            .hover(|s| s.bg(rgb(t.accent)).opacity(0.85))
                            .child(t.icon(if e.previewing { "stop" } else { "play" }, 18., t.on_accent))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_preview();
                                cx.notify();
                            })),
                    )
                    .child(button("reset", "Reset".into(), false).on_click(cx.listener(|this, _, _, cx| {
                        this.stop_preview();
                        if let Some(e) = &mut this.editor {
                            e.entry.edit = Edit::default();
                        }
                        cx.notify();
                    })))
                    .child(
                        button(
                            "hotkey",
                            match self.capture == Some(Capture::Editor) || e.entry.hotkey.is_some() {
                                true => self.hotkey_label(Capture::Editor, e.entry.hotkey),
                                false => "Set hotkey".into(),
                            },
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.start_capture(Capture::Editor);
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(rgb(t.dim))
                            .child(self.message.lock().unwrap().clone()),
                    )
                    .child(
                        button("cancel", if waiting > 0 { "Skip" } else { "Cancel" }.into(), false)
                            .on_click(cx.listener(|this, _, _, cx| this.finish_clip(false, cx))),
                    )
                    .when(waiting > 0, |d| {
                        d.child(
                            button("all", format!("Add all ({})", waiting + 1), false)
                                .on_click(cx.listener(|this, _, _, cx| this.add_all(cx))),
                        )
                    })
                    .when(ready, |d| {
                        d.child(
                            button("keep", if e.index.is_some() { "Save" } else { "Add" }.into(), true)
                                .on_click(cx.listener(|this, _, _, cx| this.finish_clip(true, cx))),
                        )
                    }),
            );
        let overlay = div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000a0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(e) = &mut this.editor {
                        e.name.leave();
                    }
                    cx.notify();
                }),
            )
            .child(card);
        self.follow_mouse(overlay, cx)
    }

    fn waveform(&self, e: &Editor, length: u32, playhead: Option<f32>) -> gpui::Div {
        let t = self.theme;
        let (track, peaks, edit) = (e.wave.clone(), e.peaks.clone(), e.entry.edit.clone());
        div().h(px(130.)).rounded_lg().bg(rgb(t.panel)).cursor_pointer().child(
            canvas(
                move |bounds, _, _| track.set(bounds),
                move |b, _, window, _| {
                    if peaks.is_empty() || length == 0 {
                        return;
                    }
                    let (start, end) = edit.range(length);
                    let x_of = |ms: f32| b.origin.x + b.size.width * (ms / length as f32);
                    let kept = Bounds::from_corners(
                        point(x_of(start as f32), b.origin.y),
                        point(x_of(end as f32), b.origin.y + b.size.height),
                    );
                    window.paint_quad(fill(kept, rgb(t.hover)));
                    let bars = (b.size.width / px(4.)) as usize;
                    for i in 0..bars {
                        let ms = (i as f32 + 0.5) / bars as f32 * length as f32;
                        let inside = ms >= start as f32 && ms <= end as f32;
                        let from = i * peaks.len() / bars;
                        let to = ((i + 1) * peaks.len() / bars).max(from + 1);
                        let peak = peaks[from..to].iter().fold(0f32, |m, p| m.max(*p));
                        let gain = match inside {
                            true => edit.envelope(ms - start as f32, (end - start) as f32) * edit.volume as f32 / 100.0,
                            false => 1.0,
                        };
                        let half = (b.size.height / 2.0 - px(8.)) * (peak * gain).min(1.0) + px(1.);
                        let bar = Bounds::new(
                            point(b.origin.x + px(i as f32 * 4.0 + 1.0), b.center().y - half),
                            size(px(2.), half * 2.0),
                        );
                        window.paint_quad(fill(bar, rgb(if inside { t.accent } else { t.raised })));
                    }
                    let line = |x: Pixels, w: f32| {
                        Bounds::new(point(x - px(w / 2.0), b.origin.y), size(px(w), b.size.height))
                    };
                    for ms in [start, end] {
                        window.paint_quad(fill(line(x_of(ms as f32), 4.0), rgb(t.text)).corner_radii(px(2.)));
                    }
                    if let Some(ms) = playhead {
                        window.paint_quad(fill(line(x_of(ms.min(end as f32)), 2.0), rgb(t.dim)));
                    }
                },
            )
            .size_full(),
        )
    }
}

fn file_name(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn new_entry(path: PathBuf) -> Entry {
    let title = file_name(&path);
    Entry { path, title, ..Default::default() }
}
