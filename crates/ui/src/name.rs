use crate::widgets::px;
use crate::Oxypad;
use gpui::{
    canvas, div, fill, point, prelude::*, rgb, size, App, Bounds, ClipboardItem, Context, ElementInputHandler,
    EntityInputHandler, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, ShapedLine, TextAlign,
    UTF16Selection, Window,
};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

#[derive(Default)]
struct Painted {
    line: Option<ShapedLine>,
    left: Pixels,
    scroll: Pixels,
}

#[derive(Default)]
pub struct Name {
    pub text: String,
    pub active: bool,
    original: String,
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
    painted: Rc<RefCell<Painted>>,
}

impl Name {
    pub fn new(text: String) -> Name {
        Name { original: text.clone(), text, ..Default::default() }
    }

    pub fn changed(&self) -> Option<&str> {
        let text = self.text.trim();
        (text != self.original.trim()).then_some(text)
    }

    pub fn leave(&mut self) {
        self.active = false;
        self.marked = None;
        self.anchor = self.caret;
    }

    fn revert(&mut self) {
        self.text = self.original.clone();
        self.caret = 0;
        self.leave();
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    fn move_to(&mut self, at: usize, extend: bool) {
        self.caret = at;
        if !extend {
            self.anchor = at;
        }
    }

    pub fn drag_to(&mut self, at: Point<Pixels>) {
        let index = self.index_at(at);
        self.move_to(index, true);
    }

    fn index_at(&self, at: Point<Pixels>) -> usize {
        let painted = self.painted.borrow();
        let index = painted.line.as_ref().map_or(0, |l| l.closest_index_for_x(at.x - painted.left + painted.scroll));
        self.text.floor_char_boundary(index)
    }

    fn before(&self, at: usize) -> usize {
        self.text[..at].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn after(&self, at: usize) -> usize {
        self.text[at..].chars().next().map_or(at, |c| at + c.len_utf8())
    }

    fn replace(&mut self, range: Range<usize>, new: &str) {
        self.text.replace_range(range.clone(), new);
        self.move_to(range.start + new.len(), false);
        self.marked = None;
    }

    fn to_utf16(&self, range: Range<usize>) -> Range<usize> {
        let count = |at: usize| self.text[..at].encode_utf16().count();
        count(range.start)..count(range.end)
    }

    fn from_utf16(&self, range: Range<usize>) -> Range<usize> {
        let start = byte_at(&self.text, range.start);
        start..byte_at(&self.text, range.end).max(start)
    }
}

fn byte_at(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        if units >= utf16 {
            return i;
        }
        units += c.len_utf16();
    }
    text.len()
}

fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

impl Oxypad {
    fn name(&self) -> Option<&Name> {
        self.editor.as_ref().map(|e| &e.name).filter(|n| n.active)
    }

    fn name_mut(&mut self) -> Option<&mut Name> {
        self.editor.as_mut().map(|e| &mut e.name).filter(|n| n.active)
    }

    pub fn name_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(name) = self.name_mut() else { return false };
        if name.marked.is_some() {
            return true;
        }
        let keys = e.keystroke.modifiers;
        let (control, extend) = (keys.control && !keys.alt, keys.shift);
        let selection = name.selection();
        match e.keystroke.key.as_str() {
            "enter" => return false,
            "escape" => name.revert(),
            "left" if !extend && !selection.is_empty() => name.move_to(selection.start, false),
            "right" if !extend && !selection.is_empty() => name.move_to(selection.end, false),
            "left" => name.move_to(name.before(name.caret), extend),
            "right" => name.move_to(name.after(name.caret), extend),
            "home" | "up" => name.move_to(0, extend),
            "end" | "down" => name.move_to(name.text.len(), extend),
            "backspace" if selection.is_empty() => name.replace(name.before(name.caret)..name.caret, ""),
            "delete" if selection.is_empty() => name.replace(name.caret..name.after(name.caret), ""),
            "backspace" | "delete" => name.replace(selection, ""),
            "a" if control => name.select_all(),
            "c" | "x" if control && !selection.is_empty() => {
                cx.write_to_clipboard(ClipboardItem::new_string(name.text[selection.clone()].to_string()));
                if e.keystroke.key == "x" {
                    name.replace(selection, "");
                }
            }
            "v" if control => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    name.replace(selection, &printable(&text));
                }
            }
            _ => return true,
        }
        cx.notify();
        true
    }

    pub fn name_field(&self, name: &Name, ready: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let accepts = name.active && self.capture.is_none();
        let (text, selection, caret) = (name.text.clone(), name.selection(), name.caret);
        let (painted, focus, view) = (name.painted.clone(), self.focus.clone(), cx.entity());
        div()
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .px(px(10.))
            .py(px(6.))
            .rounded_md()
            .bg(rgb(t.panel))
            .border_1()
            .border_color(rgb(if name.active { t.dim } else { t.border }))
            .text_size(px(15.))
            .line_height(px(18.))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_text()
            .child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window: &mut Window, cx: &mut App| {
                        if accepts {
                            window.handle_input(&focus, ElementInputHandler::new(b, view), cx);
                        }
                        let style = window.text_style();
                        let font_size = style.font_size.to_pixels(window.rem_size());
                        let run = style.to_run(text.len());
                        let line = window.text_system().shape_line(text.into(), font_size, &[run], None);
                        let mut painted = painted.borrow_mut();
                        let caret = line.x_for_index(caret);
                        let room = b.size.width - px(2.);
                        let scroll = match accepts {
                            true => painted.scroll.max(caret - room).min(caret).min((line.width - room).max(px(0.))),
                            false => px(0.),
                        };
                        let left = b.origin.x - scroll;
                        window.with_content_mask(Some(gpui::ContentMask { bounds: b, ..Default::default() }), |window| {
                            let block = |from: Pixels, width: Pixels| {
                                Bounds::new(point(left + from, b.origin.y), size(width, b.size.height))
                            };
                            if accepts && !selection.is_empty() {
                                let from = line.x_for_index(selection.start);
                                let width = line.x_for_index(selection.end) - from;
                                window.paint_quad(fill(block(from, width), rgb(t.raised)));
                            }
                            let _ = line.paint(point(left, b.origin.y), window.line_height(), TextAlign::Left, None, window, cx);
                            if accepts {
                                window.paint_quad(fill(block(caret, px(1.5)), rgb(t.text)));
                            }
                        });
                        *painted = Painted { line: Some(line), left: b.origin.x, scroll };
                    },
                )
                .size_full(),
            )
            .when(ready, |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, m: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.cancel_capture();
                        let Some(e) = &mut this.editor else { return };
                        let name = &mut e.name;
                        name.marked = None;
                        let at = name.index_at(m.position);
                        name.move_to(at, name.active && m.modifiers.shift);
                        name.active = true;
                        if m.click_count > 1 {
                            name.select_all();
                        } else {
                            this.drag = Some(crate::Drag::Name);
                        }
                        cx.notify();
                    }),
                )
            })
    }
}

impl EntityInputHandler for Oxypad {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let name = self.name()?;
        let range = name.from_utf16(range);
        *adjusted = Some(name.to_utf16(range.clone()));
        Some(name.text[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let name = self.name()?;
        Some(UTF16Selection { range: name.to_utf16(name.selection()), reversed: name.caret < name.anchor })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let name = self.name()?;
        name.marked.clone().map(|m| name.to_utf16(m))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if let Some(name) = self.name_mut() {
            name.marked = None;
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self.name_mut() else { return };
        let new = printable(text);
        if new.is_empty() && !text.is_empty() {
            return;
        }
        let range = range.map(|r| name.from_utf16(r)).or(name.marked.clone()).unwrap_or(name.selection());
        name.replace(range, &new);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self.name_mut() else { return };
        let range = range.map(|r| name.from_utf16(r)).or(name.marked.clone()).unwrap_or(name.selection());
        let (start, new) = (range.start, printable(text));
        name.replace(range, &new);
        if !new.is_empty() {
            name.marked = Some(start..start + new.len());
        }
        if let Some(s) = selected {
            name.anchor = start + byte_at(&new, s.start);
            name.caret = start + byte_at(&new, s.end);
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let name = self.name()?;
        let range = name.from_utf16(range);
        let painted = name.painted.borrow();
        let line = painted.line.as_ref()?;
        let x = |at| painted.left - painted.scroll + line.x_for_index(at);
        Some(Bounds::from_corners(point(x(range.start), bounds.top()), point(x(range.end), bounds.bottom())))
    }

    fn character_index_for_point(
        &mut self,
        at: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let name = self.name()?;
        let index = name.index_at(at);
        Some(name.to_utf16(0..index).end)
    }
}
