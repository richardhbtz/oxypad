use gpui::{canvas, div, fill, point, prelude::*, rgb, size, svg, AssetSource, Bounds, Div, Pixels, Point};
use gpui::{SharedString, Stateful, Svg};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::{borrow::Cow, cell::Cell, rc::Rc};

static SCALE: AtomicU32 = AtomicU32::new(100);

pub fn set_scale(percent: u32) {
    SCALE.store(percent, Relaxed);
}

pub fn px(value: f32) -> Pixels {
    gpui::px(value * SCALE.load(Relaxed) as f32 / 100.0)
}

pub struct Theme {
    pub background: u32,
    pub panel: u32,
    pub raised: u32,
    pub hover: u32,
    pub border: u32,
    pub text: u32,
    pub dim: u32,
    pub accent: u32,
    pub on_accent: u32,
}

pub static DARK: Theme = Theme {
    background: 0x202020,
    panel: 0x191919,
    raised: 0x333333,
    hover: 0x292929,
    border: 0x2e2e2e,
    text: 0xe4e4e4,
    dim: 0x8f8f8f,
    accent: 0xffffff,
    on_accent: 0x202020,
};

pub static LIGHT: Theme = Theme {
    background: 0xfafafa,
    panel: 0xf0f0f0,
    raised: 0xdedede,
    hover: 0xebebeb,
    border: 0xdcdcdc,
    text: 0x2b2b2b,
    dim: 0x6e6e6e,
    accent: 0x000000,
    on_accent: 0xfafafa,
};

macro_rules! icons {
    ($($name:literal)*) => {
        fn icon_data(path: &str) -> Option<&'static [u8]> {
            match path {
                $($name => Some(include_bytes!(concat!("../icons/", $name, ".svg"))),)*
                _ => None,
            }
        }
    };
}

icons! {
    "pencil-simple" "play" "pause" "stop" "skip-back" "skip-forward" "headphones" "microphone" "speaker-high" "speaker-slash"
    "repeat" "queue" "plus" "trash" "music-notes" "keyboard" "gear-six" "moon" "sun"
}

pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(icon_data(path).map(Cow::Borrowed))
    }
    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

#[derive(Clone, Default)]
pub struct Track(Rc<Cell<Bounds<Pixels>>>);

impl Track {
    pub fn set(&self, bounds: Bounds<Pixels>) {
        self.0.set(bounds);
    }
    pub fn fraction(&self, at: Point<Pixels>) -> f32 {
        let b = self.0.get();
        ((at.x - b.origin.x) / b.size.width.max(px(1.))).clamp(0.0, 1.0)
    }
}

impl Theme {
    pub fn icon(&self, name: &'static str, side: f32, color: u32) -> Svg {
        svg().path(name).flex_none().size(px(side)).text_color(rgb(color))
    }

    pub fn button(&self, id: &'static str) -> Stateful<Div> {
        let raised = self.raised;
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(32.))
            .rounded_full()
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(raised)))
            .active(|s| s.opacity(0.6))
    }

    pub fn icon_button(&self, id: &'static str, name: &'static str, color: u32) -> Stateful<Div> {
        self.button(id).child(self.icon(name, 17., color))
    }

    pub fn slider(&self, track: &Track, value: f32) -> Div {
        let track = track.clone();
        let value = value.clamp(0.0, 1.0);
        let (rail, bar, knob) = (self.raised, self.accent, self.text);
        div().h(px(20.)).cursor_pointer().child(
            canvas(
                move |bounds, _, _| track.set(bounds),
                move |b, _, window, _| {
                    let line = |width| Bounds::new(point(b.origin.x, b.center().y - px(2.)), size(width, px(4.)));
                    window.paint_quad(fill(line(b.size.width), rgb(rail)).corner_radii(px(2.)));
                    window.paint_quad(fill(line(b.size.width * value), rgb(bar)).corner_radii(px(2.)));
                    let x = b.origin.x + (b.size.width - px(12.)) * value;
                    let dot = Bounds::new(point(x, b.center().y - px(6.)), size(px(12.), px(12.)));
                    window.paint_quad(fill(dot, rgb(knob)).corner_radii(px(6.)));
                },
            )
            .size_full(),
        )
    }
}
