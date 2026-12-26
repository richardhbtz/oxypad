#![windows_subsystem = "windows"]

mod editor;
mod name;
mod settings;
mod setup;
mod widgets;

use gpui::{
    div, prelude::*, rgb, size, App, Bounds, Context, ExternalPaths, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, MouseMoveEvent, PathPromptOptions, Pixels, Point, SharedString, TitlebarOptions, Window,
    WindowBounds, WindowOptions,
};
use oxypad::hotkeys::{self, Hotkeys, Key, STOP_KEY};
use oxypad::player::{Player, Status};
use oxypad::soundlist::{self, Entry};
use oxypad::tray::{self, Tray};
use oxypad::{autostart, remote, speaker::Speaker};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    Arc, Mutex, MutexGuard,
};
use std::time::Duration;
use settings::Settings;
use setup::Setup;
use widgets::{px, set_scale, Icons, Theme, Track, DARK, LIGHT};

const EXTENSIONS: [&str; 7] = ["mp3", "m4a", "aac", "wav", "flac", "ogg", "mp4"];
const LENGTH_WIDTH: f32 = 64.;
const HOTKEY_WIDTH: f32 = 120.;

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Add,
    Edit(usize),
    Remove(usize),
    Play,
    PlayPause,
    Stop,
    Step(i32),
}

type MouseHandler = Box<dyn Fn(&gpui::MouseDownEvent, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Seek,
    Volume,
    ClipStart,
    ClipEnd,
    ClipVolume,
    FadeIn,
    FadeOut,
    Name,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Sounds,
    Settings,
}

#[derive(Clone, Copy, PartialEq)]
enum Capture {
    Row(usize),
    Editor,
}

struct Outputs {
    speakers: AtomicBool,
    mic: AtomicBool,
}

struct Oxypad {
    player: Arc<Mutex<Player>>,
    message: Arc<Mutex<String>>,
    hotkeys: Option<Hotkeys>,
    hotkeys_on: bool,
    capture: Option<Capture>,
    settings: Settings,
    autostart: bool,
    page: Page,
    theme: &'static Theme,
    selected: usize,
    drag: Option<Drag>,
    editor: Option<editor::Editor>,
    queue: VecDeque<PathBuf>,
    seek_to: f32,
    seek_track: Track,
    volume_track: Track,
    repeat: bool,
    play_next: bool,
    was_playing: bool,
    outputs: Arc<Outputs>,
    focus: FocusHandle,
    setup: Setup,
    stream: Option<Box<dyn std::any::Any>>,
}

impl Oxypad {
    fn new(settings: Settings, hidden: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut message = String::new();
        let list = soundlist::own_path()
            .and_then(|p| soundlist::load(&p))
            .or_else(|_| soundlist::load(&soundlist::soundpad_path()?))
            .unwrap_or_default();
        let (speaker, stream) = match Speaker::open() {
            Ok((s, stream)) => (Some(s), Some(Box::new(stream) as Box<dyn std::any::Any>)),
            Err(e) => {
                message = format!("{e:#}");
                (None, None)
            }
        };
        let player = Arc::new(Mutex::new(Player::new(list, speaker, Some(-18.0), 1.0)));
        player.lock().unwrap().set_overlap(!settings.stop_current);
        let setup = Setup::read();
        if message.is_empty() && !setup.installed() {
            message = "Set up your microphone in Settings".into();
        }
        let message = Arc::new(Mutex::new(message));
        let outputs = Arc::new(Outputs { speakers: true.into(), mic: true.into() });

        let mut hotkeys = None;
        if remote::serve(player.clone()).is_err() {
            *message.lock().unwrap() = "Already running".into();
        } else {
            let (player, message, outputs) = (player.clone(), message.clone(), outputs.clone());
            hotkeys = Some(Hotkeys::start(move |key| {
                let mut p = player.lock().unwrap();
                match key {
                    STOP_KEY => p.stop(),
                    _ => {
                        if let Some(i) = p.list.iter().position(|e| e.hotkey == Some(key)) {
                            play(&mut p, i, &outputs, &message);
                        }
                    }
                }
            }));
            Self::close_to_tray(hidden, window, cx);
        }
        if hidden {
            cx.spawn_in(window, async move |this, cx| {
                while tray::unopened() {
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                }
                let _ = this.update_in(cx, |_, window, _| window.activate_window());
            })
            .detach();
        }

        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                break;
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let this = Oxypad {
            player,
            message,
            hotkeys,
            hotkeys_on: true,
            capture: None,
            selected: 0,
            theme: if settings.light { &LIGHT } else { &DARK },
            settings,
            autostart: autostart::enabled(),
            page: Page::Sounds,
            drag: None,
            editor: None,
            queue: VecDeque::new(),
            seek_to: 0.0,
            seek_track: Track::default(),
            volume_track: Track::default(),
            repeat: false,
            play_next: false,
            was_playing: false,
            outputs,
            focus,
            setup,
            stream,
        };
        this.apply_hotkeys();
        this
    }

    fn close_to_tray(hidden: bool, window: &Window, cx: &Context<Self>) {
        let Ok(RawWindowHandle::Win32(handle)) = HasWindowHandle::window_handle(window).map(|h| h.as_raw()) else { return };
        let Some(tray) = Tray::start(handle.hwnd.get(), hidden) else { return };
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = this.update(cx, |this, _| this.cancel_capture());
            !tray.hide()
        });
    }

    fn player(&self) -> MutexGuard<'_, Player> {
        self.player.lock().unwrap()
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let (ended, index, count) = {
            let p = self.player();
            (p.status() == Status::Stopped && p.duration_ms() > 0, p.index(), p.list.len())
        };
        if ended && self.was_playing {
            if let Some(i) = index {
                if self.repeat {
                    self.play(i);
                } else if self.play_next && i + 1 < count {
                    self.selected = i + 1;
                    self.play(i + 1);
                }
            }
        }
        let playing = self.player().status() != Status::Stopped;
        self.was_playing = playing;
        if let Some(e) = self.editor.as_mut().filter(|_| !playing) {
            e.previewing = false;
        }
        cx.notify();
    }

    fn play(&self, index: usize) {
        play(&mut self.player(), index, &self.outputs, &self.message);
    }

    fn save(&self) {
        let result = soundlist::own_path().and_then(|p| soundlist::save(&p, &self.player().list));
        if let Err(e) = result {
            *self.message.lock().unwrap() = format!("{e:#}");
        }
        self.apply_hotkeys();
    }

    fn apply_hotkeys(&self) {
        let Some(hotkeys) = &self.hotkeys else { return };
        let mut keys = Vec::new();
        if self.hotkeys_on && self.capture.is_none() {
            keys.push(STOP_KEY);
            for key in self.player().list.iter().filter_map(|e| e.hotkey) {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        let taken: Vec<_> = hotkeys.set(keys).into_iter().map(soundlist::hotkey_name).collect();
        if !taken.is_empty() {
            *self.message.lock().unwrap() = format!("Used by another program: {}", taken.join(", "));
        }
    }

    fn start_capture(&mut self, capture: Capture) {
        self.capture = Some(capture);
        self.message.lock().unwrap().clear();
        self.apply_hotkeys();
    }

    fn cancel_capture(&mut self) {
        if self.capture.take().is_some() {
            self.apply_hotkeys();
        }
    }

    fn capture_key(&mut self, capture: Capture) {
        let key = match hotkeys::pressed() {
            None => return,
            Some((0x1B, 0)) => return self.cancel_capture(),
            Some((0x08 | 0x2E, 0)) => None,
            Some(STOP_KEY) => {
                *self.message.lock().unwrap() = "Reserved by Oxypad".into();
                return;
            }
            Some((key, 0 | 4)) if !hotkeys::works_alone(key) => {
                *self.message.lock().unwrap() = "Add Ctrl, Alt or Win".into();
                return;
            }
            key => key,
        };
        self.capture = None;
        self.message.lock().unwrap().clear();
        match capture {
            Capture::Row(index) => {
                self.assign_hotkey(index, key);
                self.save();
            }
            Capture::Editor => {
                if let Some(e) = &mut self.editor {
                    e.set_hotkey(key);
                }
                self.apply_hotkeys();
            }
        }
    }

    fn assign_hotkey(&self, index: usize, key: Option<Key>) {
        for (i, e) in self.player().list.iter_mut().enumerate() {
            if i == index {
                e.hotkey = key;
            } else if key.is_some() && e.hotkey == key {
                e.hotkey = None;
            }
        }
    }

    fn hotkey_label(&self, capture: Capture, key: Option<Key>) -> String {
        match (self.capture == Some(capture), key) {
            (true, _) => "Press keys...".into(),
            (_, Some(key)) => soundlist::hotkey_name(key),
            _ => "Set".into(),
        }
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let options = PathPromptOptions { files: true, directories: false, multiple: true, prompt: None };
        let picked = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| this.add(&paths, cx));
            }
        })
        .detach();
    }

    fn run(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::Add => self.browse(cx),
            Action::Edit(index) => self.edit(index, cx),
            Action::Remove(index) => {
                let count = self.player().list.len();
                if index < count {
                    self.player().remove(index);
                    self.save();
                    if index < self.selected {
                        self.selected -= 1;
                    }
                    self.selected = self.selected.min(count.saturating_sub(2));
                }
            }
            Action::Play => self.play(self.selected),
            Action::PlayPause => {
                let status = self.player().status();
                match status {
                    Status::Stopped => self.play(self.selected),
                    _ => self.player().toggle_pause(),
                }
            }
            Action::Stop => self.player().stop(),
            Action::Step(by) => {
                let next = self.selected as i64 + by as i64;
                let count = self.player().list.len() as i64;
                if (0..count).contains(&next) {
                    self.selected = next as usize;
                    self.play(self.selected);
                }
            }
        }
        cx.notify();
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(capture) = self.capture {
            self.capture_key(capture);
            return cx.notify();
        }
        if self.editor.is_some() {
            return self.editor_key(e, cx);
        }
        if self.page == Page::Settings {
            match e.keystroke.key.as_str() {
                "escape" => self.show(Page::Sounds, cx),
                "space" => self.run(Action::PlayPause, cx),
                _ => {}
            }
            return;
        }
        let last = self.player().list.len().saturating_sub(1);
        match e.keystroke.key.as_str() {
            "enter" => self.run(Action::Play, cx),
            "space" => self.run(Action::PlayPause, cx),
            "delete" => self.run(Action::Remove(self.selected), cx),
            "up" => self.selected = self.selected.saturating_sub(1),
            "down" => self.selected = (self.selected + 1).min(last),
            _ => return,
        }
        cx.notify();
    }

    fn toggle_output(&self, mic: bool) {
        let (this, other) = match mic {
            true => (&self.outputs.mic, &self.outputs.speakers),
            false => (&self.outputs.speakers, &self.outputs.mic),
        };
        if other.load(Relaxed) {
            this.fetch_xor(true, Relaxed);
        }
    }

    fn drag_to(&mut self, at: Point<Pixels>) {
        match self.drag {
            Some(Drag::Volume) => {
                let percent = (self.volume_track.fraction(at) * 100.0).round() as u32;
                self.player().set_volume(percent, false);
            }
            Some(Drag::Seek) => self.seek_to = self.seek_track.fraction(at),
            Some(drag) => {
                if let Some(e) = &mut self.editor {
                    e.drag_to(drag, at);
                }
            }
            None => {}
        }
    }

    fn drop_slider(&mut self) {
        match self.drag.take() {
            Some(Drag::Seek) => {
                let mut p = self.player();
                let ms = p.duration_ms() as f32 * self.seek_to;
                p.seek(ms as u64);
            }
            None | Some(Drag::Volume | Drag::Name) => {}
            Some(_) if self.editor.as_ref().is_some_and(|e| e.previewing) => self.preview(),
            Some(_) => {}
        }
    }

    fn follow_mouse(&self, element: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        element
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.add(paths.paths(), cx)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.drag.is_some() {
                    if e.pressed_button == Some(MouseButton::Left) {
                        this.drag_to(e.position);
                    } else {
                        this.drop_slider();
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.drop_slider()))
    }

    fn start_drag(&self, drag: Drag, cx: &mut Context<Self>) -> MouseHandler {
        Box::new(cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
            this.drag = Some(drag);
            this.drag_to(e.position);
            cx.notify();
        }))
    }

    fn sidebar(&self, count: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let hotkeys_on = self.hotkeys_on;
        let settings = self.page == Page::Settings;
        let entry = |id: &'static str, icon: &'static str, color: u32, label: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_3()
                .h(px(36.))
                .px_3()
                .rounded_lg()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(t.raised)))
                .child(t.icon(icon, 17., color))
                .child(div().flex_1().child(label))
        };
        let dark = std::ptr::eq(t, &DARK);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .w(px(196.))
            .p_3()
            .bg(rgb(t.panel))
            .child(
                entry("sounds", "music-notes", if settings { t.dim } else { t.accent }, "My Sounds")
                    .when(!settings, |d| d.bg(rgb(t.raised)).font_weight(FontWeight::SEMIBOLD))
                    .on_click(cx.listener(|this, _, _, cx| this.show(Page::Sounds, cx)))
                    .child(div().text_color(rgb(t.dim)).child(count.to_string())),
            )
            .child(entry("add", "plus", t.dim, "Add sounds").on_click(cx.listener(|this, _, _, cx| this.run(Action::Add, cx))))
            .child(div().flex_1())
            .child(
                entry("hotkeys", "keyboard", if hotkeys_on { t.accent } else { t.dim }, "Hotkeys")
                    .child(div().text_color(rgb(t.dim)).child(if hotkeys_on { "On" } else { "Off" }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hotkeys_on = !this.hotkeys_on;
                        this.apply_hotkeys();
                        cx.notify();
                    })),
            )
            .child(
                entry("theme", if dark { "moon" } else { "sun" }, t.dim, if dark { "Dark" } else { "Light" }).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.toggle_theme();
                        cx.notify();
                    }),
                ),
            )
            .child(
                entry("settings", "gear-six", if settings { t.accent } else { t.dim }, "Settings")
                    .when(settings, |d| d.bg(rgb(t.raised)).font_weight(FontWeight::SEMIBOLD))
                    .on_click(cx.listener(|this, _, _, cx| this.show(Page::Settings, cx))),
            )
    }

    fn table(&self, list: &[Entry], active: Option<usize>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let rows: Vec<_> = list.iter().enumerate().map(|(i, e)| self.row(i, e, active == Some(i), cx)).collect();
        let empty = rows.is_empty();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .p_3()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(28.))
                    .px_3()
                    .mb_1()
                    .text_size(px(12.))
                    .text_color(rgb(t.dim))
                    .child(div().w(px(36.)).child("#"))
                    .child(div().flex_1().child("Name"))
                    .child(div().w(px(LENGTH_WIDTH)).child("Length"))
                    .child(div().w(px(HOTKEY_WIDTH)).child("Hotkey"))
                    .child(div().w(px(52.))),
            )
            .child(div().id("list").flex().flex_col().flex_1().min_h_0().gap(px(2.)).overflow_y_scroll().children(rows).when(
                empty,
                |d| {
                    d.child(
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(t.dim))
                            .child("Drop sounds here"),
                    )
                },
            ))
    }

    fn row(&self, i: usize, e: &Entry, active: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let selected = i == self.selected;
        let name = e.name();
        let group = SharedString::from(format!("row{i}"));
        let color = match (active, e.path.exists()) {
            (true, _) => t.accent,
            (_, true) => t.text,
            _ => t.dim,
        };
        div()
            .id(("sound", i))
            .group(group.clone())
            .flex()
            .flex_none()
            .items_center()
            .h(px(38.))
            .px_3()
            .rounded_lg()
            .text_color(rgb(color))
            .map(|d| if selected { d.bg(rgb(t.raised)) } else { d.hover(|s| s.bg(rgb(t.hover))) })
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                this.selected = i;
                this.cancel_capture();
                if e.click_count() == 2 {
                    this.play(i);
                }
                cx.notify();
            }))
            .child(div().flex_none().w(px(36.)).map(|d| match active {
                true => d.child(t.icon("speaker-high", 16., t.accent)),
                false => d.text_color(rgb(t.dim)).child((i + 1).to_string()),
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pr_3()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(SharedString::from(name)),
            )
            .child(div().flex_none().w(px(LENGTH_WIDTH)).text_color(rgb(t.dim)).child(e.duration.clone()))
            .child(div().flex_none().flex().w(px(HOTKEY_WIDTH)).child(
                div()
                    .id(("hotkey", i))
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(t.text)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.selected = i;
                        this.start_capture(Capture::Row(i));
                        cx.notify();
                    }))
                    .when(e.hotkey.is_none() && self.capture != Some(Capture::Row(i)), |d| {
                        d.opacity(0.).group_hover(group.clone(), |s| s.opacity(1.))
                    })
                    .px_2()
                    .py(px(2.))
                    .rounded_md()
                    .bg(rgb(if selected { t.background } else { t.raised }))
                    .text_size(px(11.))
                    .text_color(rgb(t.dim))
                    .whitespace_nowrap()
                    .child(self.hotkey_label(Capture::Row(i), e.hotkey)),
            ))
            .child(
                div()
                    .id(("edit", i))
                    .flex()
                    .flex_none()
                    .justify_center()
                    .w(px(26.))
                    .opacity(0.)
                    .group_hover(group.clone(), |s| s.opacity(1.))
                    .child(t.icon("pencil-simple", 16., t.dim))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.run(Action::Edit(i), cx);
                    })),
            )
            .child(
                div()
                    .id(("remove", i))
                    .flex()
                    .flex_none()
                    .justify_center()
                    .w(px(26.))
                    .opacity(0.)
                    .group_hover(group, |s| s.opacity(1.))
                    .child(t.icon("trash", 16., t.dim))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.run(Action::Remove(i), cx);
                    })),
            )
    }

    fn player_bar(&self, title: String, position: u64, duration: u64, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let on = |enabled: bool| if enabled { t.accent } else { t.dim };
        let seeking = self.drag == Some(Drag::Seek);
        let shown = if seeking { self.seek_to } else { position as f32 / duration.max(1) as f32 };
        let shown_ms = if seeking { (duration as f32 * self.seek_to) as u64 } else { position };
        let (volume, muted, status) = {
            let p = self.player();
            (p.volume(), p.muted(), p.status())
        };
        let message = self.message.lock().unwrap().clone();
        let main = if status == Status::Playing { "pause" } else { "play" };
        let time = |ms| div().w(px(32.)).text_size(px(11.)).text_color(rgb(t.dim)).child(clock(ms));
        let action = |id, icon, action| {
            t.icon_button(id, icon, t.text).on_click(cx.listener(move |this, _, _, cx| this.run(action, cx)))
        };
        let transport = div()
            .flex()
            .items_center()
            .gap_1()
            .child(t.icon_button("repeat", "repeat", on(self.repeat)).on_click(cx.listener(|this, _, _, cx| {
                this.repeat = !this.repeat;
                cx.notify();
            })))
            .child(action("previous", "skip-back", Action::Step(-1)))
            .child(
                t.button("play")
                    .size(px(38.))
                    .mx_1()
                    .bg(rgb(t.accent))
                    .hover(|s| s.bg(rgb(t.accent)).opacity(0.85))
                    .child(t.icon(main, 18., t.on_accent))
                    .on_click(cx.listener(|this, _, _, cx| this.run(Action::PlayPause, cx))),
            )
            .child(action("next", "skip-forward", Action::Step(1)))
            .child(action("stop", "stop", Action::Stop));
        let speakers = self.outputs.speakers.load(Relaxed);
        let mic = self.outputs.mic.load(Relaxed);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_4()
            .h(px(84.))
            .px_4()
            .bg(rgb(t.panel))
            .border_t_1()
            .border_color(rgb(t.border))
            .child(
                div()
                    .w(px(180.))
                    .flex_none()
                    .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().truncate().text_size(px(11.)).text_color(rgb(t.dim)).child(message)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .child(transport.child(
                        t.icon_button("continue", "queue", on(self.play_next)).on_click(cx.listener(|this, _, _, cx| {
                            this.play_next = !this.play_next;
                            cx.notify();
                        })),
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .w_full()
                            .gap_2()
                            .child(time(shown_ms))
                            .child(
                                t.slider(&self.seek_track, shown)
                                    .flex_1()
                                    .on_mouse_down(MouseButton::Left, self.start_drag(Drag::Seek, cx)),
                            )
                            .child(time(duration).text_right()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(t.icon_button("speakers", "headphones", on(speakers)).on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_output(false);
                        cx.notify();
                    })))
                    .child(t.icon_button("mic", "microphone", on(mic)).on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_output(true);
                        cx.notify();
                    })))
                    .child(div().w(px(1.)).h(px(20.)).mx_2().bg(rgb(t.border)))
                    .child(
                        t.icon_button("mute", if muted { "speaker-slash" } else { "speaker-high" }, t.dim).on_click(
                            cx.listener(|this, _, _, cx| {
                                let mut p = this.player();
                                let (v, m) = (p.volume(), p.muted());
                                p.set_volume(v, !m);
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        t.slider(&self.volume_track, if muted { 0.0 } else { volume as f32 / 100.0 })
                            .w(px(88.))
                            .on_mouse_down(MouseButton::Left, self.start_drag(Drag::Volume, cx)),
                    ),
            )
    }
}

fn play(p: &mut Player, index: usize, outputs: &Outputs, message: &Mutex<String>) {
    let mic = outputs.mic.load(Relaxed);
    *message.lock().unwrap() = match p.play(index, outputs.speakers.load(Relaxed), mic) {
        Ok(()) if mic && p.mic_links() == 0 => "Microphone not in use".into(),
        Ok(()) => String::new(),
        Err(_) => "Can't play this file".into(),
    };
}

fn clock(ms: u64) -> String {
    format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
}

impl Render for Oxypad {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !window.is_window_active() {
            self.cancel_capture();
        }
        window.set_rem_size(px(16.));
        let t = self.theme;
        let (list, status, index, position, duration) = {
            let p = self.player();
            (p.list.clone(), p.status(), p.index(), p.position_ms(), p.duration_ms())
        };
        let playing = status != Status::Stopped;
        let (position, duration) = if playing { (position, duration) } else { (0, 0) };
        let active = index.filter(|_| playing);
        let title = list.get(active.unwrap_or(self.selected)).map(|e| e.title.clone()).unwrap_or_default();
        let editor = self.editor.as_ref().map(|e| self.editor_view(e, cx).into_any_element());
        self.follow_mouse(div(), cx)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(t.background))
            .text_color(rgb(t.text))
            .text_size(px(13.))
            .line_height(px(18.))
            .font_family("Segoe UI")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(list.len(), cx))
                    .child(match self.page {
                        Page::Sounds => self.table(&list, active, cx).into_any_element(),
                        Page::Settings => self.settings_page(cx).into_any_element(),
                    }),
            )
            .child(self.player_bar(title, position, duration, cx))
            .children(editor)
    }
}

fn main() {
    if let Some(code) = setup::run_from_arguments() {
        std::process::exit(code);
    }
    let hidden = std::env::args().any(|a| a == autostart::HIDDEN);
    if tray::show_running() {
        return;
    }
    gpui_platform::application().with_assets(Icons).run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let settings = Settings::load();
        set_scale(settings.scale);
        let bounds = Bounds::centered(None, size(px(860.), px(560.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                show: !hidden,
                window_min_size: Some(size(px(720.), px(360.))),
                titlebar: Some(TitlebarOptions { title: Some("Oxypad".into()), ..Default::default() }),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| Oxypad::new(settings, hidden, window, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
