use crate::widgets::{px, set_scale, DARK, LIGHT};
use crate::{Oxypad, Page};
use gpui::{div, prelude::*, rgb, size, Context, Div, FontWeight, Stateful, Window};
use oxypad::{autostart, soundlist};
use std::path::PathBuf;

const SCALES: [u32; 7] = [90, 100, 110, 125, 150, 175, 200];

#[derive(Clone)]
pub struct Settings {
    pub scale: u32,
    pub light: bool,
    pub stop_current: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { scale: 100, light: false, stop_current: true }
    }
}

fn file() -> anyhow::Result<PathBuf> {
    Ok(soundlist::own_path()?.with_file_name("settings.txt"))
}

impl Settings {
    pub fn load() -> Settings {
        let mut settings = Settings::default();
        let text = file().and_then(|f| Ok(std::fs::read_to_string(f)?)).unwrap_or_default();
        for (name, value) in text.lines().filter_map(|l| l.split_once('=')) {
            match name.trim() {
                "scale" => settings.scale = value.trim().parse().unwrap_or(100).clamp(SCALES[0], SCALES[SCALES.len() - 1]),
                "theme" => settings.light = value.trim() == "light",
                "stop_current" => settings.stop_current = value.trim() != "false",
                _ => {}
            }
        }
        settings
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let file = file()?;
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let theme = if self.light { "light" } else { "dark" };
        std::fs::write(file, format!("scale={}\ntheme={theme}\nstop_current={}\n", self.scale, self.stop_current))?;
        Ok(())
    }
}

impl Oxypad {
    fn save_settings(&self) {
        if let Err(e) = self.settings.save() {
            *self.message.lock().unwrap() = format!("{e:#}");
        }
    }

    pub fn toggle_theme(&mut self) {
        self.settings.light = !self.settings.light;
        self.theme = if self.settings.light { &LIGHT } else { &DARK };
        self.save_settings();
    }

    pub fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        self.cancel_capture();
        self.page = page;
        if page == Page::Settings {
            self.refresh_setup();
        }
        cx.notify();
    }

    fn change_scale(&mut self, scale: u32, window: &mut Window, cx: &mut Context<Self>) {
        let ratio = scale as f32 / self.settings.scale as f32;
        self.settings.scale = scale;
        set_scale(scale);
        self.save_settings();
        if !window.is_maximized() && !window.is_fullscreen() {
            let now = window.viewport_size();
            let mut wanted = size(now.width * ratio, now.height * ratio);
            if let Some(display) = window.display(cx) {
                let screen = display.bounds().size;
                wanted = size(wanted.width.min(screen.width * 0.9), wanted.height.min(screen.height * 0.85));
            }
            window.resize(wanted);
        }
        cx.notify();
    }

    fn toggle_stop_current(&mut self, cx: &mut Context<Self>) {
        self.settings.stop_current = !self.settings.stop_current;
        self.player().set_overlap(!self.settings.stop_current);
        self.save_settings();
        cx.notify();
    }

    fn toggle_autostart(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = autostart::set(!self.autostart) {
            *self.message.lock().unwrap() = format!("{e:#}");
        }
        self.autostart = autostart::enabled();
        cx.notify();
    }

    pub fn settings_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let choices = SCALES.map(|scale| {
            let chosen = scale == self.settings.scale;
            div()
                .id(("scale", scale as usize))
                .px_3()
                .h(px(30.))
                .flex()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .map(|d| match chosen {
                    true => d.bg(rgb(t.accent)).text_color(rgb(t.on_accent)),
                    false => d.hover(|s| s.bg(rgb(t.raised))),
                })
                .child(format!("{scale}%"))
                .on_click(cx.listener(move |this, _, window, cx| this.change_scale(scale, window, cx)))
        });
        div()
            .id("settings")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .p_5()
            .gap_4()
            .overflow_y_scroll()
            .child(div().text_size(px(18.)).line_height(px(24.)).font_weight(FontWeight::SEMIBOLD).child("Settings"))
            .child(self.setup_view(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .bg(rgb(t.panel))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Interface size"))
                    .child(div().flex().flex_wrap().gap_1().children(choices)),
            )
            .child(
                self.switch_row(
                    "stop-current",
                    "Stop the current sound when a new one starts",
                    "When off, sounds play over each other",
                    self.settings.stop_current,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_stop_current(cx))),
            )
            .child(
                self.switch_row("autostart", "Start with Windows", "Opens in the tray when you sign in", self.autostart)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_autostart(cx))),
            )
    }

    fn switch_row(&self, id: &'static str, title: &'static str, note: &'static str, on: bool) -> Stateful<Div> {
        let t = self.theme;
        let switch = div()
            .flex()
            .flex_none()
            .items_center()
            .w(px(38.))
            .h(px(22.))
            .p(px(3.))
            .rounded_full()
            .bg(rgb(if on { t.accent } else { t.raised }))
            .when(on, |d| d.justify_end())
            .child(div().size(px(16.)).rounded_full().bg(rgb(if on { t.on_accent } else { t.dim })));
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .p_4()
            .rounded_lg()
            .bg(rgb(t.panel))
            .cursor_pointer()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(div().text_size(px(12.)).text_color(rgb(t.dim)).child(note)),
            )
            .child(switch)
    }
}
