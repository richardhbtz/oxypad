use crate::widgets::px;
use crate::Oxypad;
use gpui::{div, prelude::*, rgb, Context, FontWeight, SharedString};
use oxypad::install::{self, Mic};
use oxypad::speaker::Speaker;
use std::time::Duration;

const INSTALL: &str = "--install-effect";
const UNINSTALL: &str = "--uninstall-effect";
const ALLOW_UNSIGNED: &str = "--allow-unsigned";

pub fn run_from_arguments() -> Option<i32> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = match arguments.first()?.as_str() {
        INSTALL => install::install_by_id(arguments.get(1)?, arguments.iter().any(|a| a == ALLOW_UNSIGNED)),
        UNINSTALL => install::uninstall(),
        _ => return None,
    };
    Some(match result {
        Ok(()) => 0,
        Err(e) => {
            install::show_error(&format!("{e:#}"));
            1
        }
    })
}

#[derive(Default)]
pub struct Setup {
    mics: Vec<Mic>,
    unsigned_allowed: bool,
    busy: bool,
    note: String,
}

impl Setup {
    pub fn read() -> Setup {
        let mut mics = install::microphones().unwrap_or_default();
        mics.retain(|m| m.active || m.installed);
        Setup { mics, unsigned_allowed: install::unsigned_allowed(), busy: false, note: String::new() }
    }

    pub fn installed(&self) -> bool {
        self.mics.iter().any(|m| m.installed)
    }
}

impl Oxypad {
    pub fn refresh_setup(&mut self) {
        if !self.setup.busy {
            self.setup = Setup::read();
        }
    }

    fn run_setup(&mut self, arguments: String, cx: &mut Context<Self>) {
        if self.setup.busy {
            return;
        }
        self.setup.busy = true;
        self.setup.note = "Waiting for Windows...".into();
        let finished = cx.background_executor().spawn(async move { install::run_elevated(&arguments) });
        cx.spawn(async move |this, cx| {
            let result = finished.await;
            for _ in 0..10 {
                let opened = !matches!(result, Ok(true)) || this.update(cx, |this, _| this.reopen_speaker()).unwrap_or(true);
                if opened {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(300)).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.setup = Setup::read();
                this.setup.note = match result {
                    Ok(true) => "Done".into(),
                    Ok(false) => "Not finished".into(),
                    Err(e) => format!("{e:#}"),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn reopen_speaker(&mut self) -> bool {
        let Ok((speaker, stream)) = Speaker::open() else { return false };
        self.player().set_speaker(speaker);
        self.stream = Some(Box::new(stream));
        true
    }

    pub fn setup_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let setup = &self.setup;
        let button = |id: gpui::ElementId, label: &'static str, primary: bool| {
            let (back, text) = if primary { (t.accent, t.on_accent) } else { (t.raised, t.text) };
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .px_3()
                .h(px(28.))
                .rounded_md()
                .cursor_pointer()
                .bg(rgb(back))
                .text_color(rgb(text))
                .when(setup.busy, |d| d.opacity(0.4))
                .hover(|s| s.opacity(0.85))
                .child(label)
        };
        let rows: Vec<_> = setup
            .mics
            .iter()
            .enumerate()
            .map(|(i, mic)| {
                let name = if mic.active { mic.name.clone() } else { format!("{} (not connected)", mic.name) };
                let row = div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .h(px(34.))
                    .child(t.icon("microphone", 16., if mic.installed { t.accent } else { t.dim }))
                    .child(div().flex_1().min_w_0().truncate().child(SharedString::from(name)));
                if mic.installed {
                    return row.child(div().flex_none().text_color(rgb(t.dim)).child("Installed"));
                }
                let mut arguments = format!("{INSTALL} {}", mic.id);
                if !setup.unsigned_allowed {
                    arguments = format!("{arguments} {ALLOW_UNSIGNED}");
                }
                row.child(
                    button(("install", i).into(), "Install", true)
                        .on_click(cx.listener(move |this, _, _, cx| this.run_setup(arguments.clone(), cx))),
                )
            })
            .collect();
        let small = |text: SharedString| div().text_size(px(12.)).text_color(rgb(t.dim)).child(text);
        let empty = rows.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded_lg()
            .bg(rgb(t.panel))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(28.))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Microphone"))
                    .when(setup.installed(), |d| {
                        d.child(
                            button("uninstall".into(), "Uninstall", false)
                                .on_click(cx.listener(|this, _, _, cx| this.run_setup(UNINSTALL.into(), cx))),
                        )
                    }),
            )
            .children(rows)
            .when(empty, |d| d.child(small("No microphone found".into())))
            .child(small("You may need to restart apps that use audio.".into()))
            .when(!setup.unsigned_allowed, |d| {
                d.child(small(
                    "Installing also lets Windows load any unsigned audio effect and turns off protected audio. \
                     Some DRM-protected playback may stop working."
                        .into(),
                ))
            })
            .when(!setup.note.is_empty(), |d| {
                d.child(div().text_size(px(12.)).child(SharedString::from(setup.note.clone())))
            })
    }
}
