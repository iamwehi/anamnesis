//! The parts that the pages are made of. Every control says to the kit what it does, in the order in which it is on the
//! page, so all of them work with the keyboard.
use crate::{
    app::{App, Message, run},
    json::{Path, s},
};
use iced::{
    Alignment, Background, Border, Color, Element, Fill, Font, Length, Padding,
    font::Weight,
    widget::{Id, Space, button, column, container, row, text, text_editor, text_input},
};
use serde_json::{Value as Json, json};
use std::cell::{Cell, RefCell};

pub type El<'a> = Element<'a, Message>;

/// Where the keyboard is. Not a number on the page: a list can get longer while the user looks at it, and then the
/// number would mean another button.
#[derive(Clone, PartialEq, Debug)]
pub struct Spot {
    /// The page, or the question in front of it.
    layer: u64,
    label: String,
    /// Among controls with the same words. If their number changes, nobody knows which one was meant.
    nth: usize,
    of: usize,
}
fn layer(app: &App) -> u64 {
    match (&app.problem, &app.dialog) {
        (Some(_), _) => u64::MAX,
        (None, Some(_)) => u64::MAX - 1,
        (None, None) => app.page().map_or(0, |p| p.id),
    }
}

pub enum Target {
    Press(Message),
    Field(String),
}

/// The colours of the phone apps. Text on its background always has a contrast of more than 4.5.
#[derive(Clone, Copy)]
pub struct Look {
    pub back: Color,
    pub card: Color,
    pub text: Color,
    pub soft: Color,
    pub line: Color,
    pub main: Color,
    pub on_main: Color,
    pub tint: Color,
    pub on_tint: Color,
    pub serious: Color,
}
const fn c(hex: u32) -> Color {
    Color::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}
pub const LIGHT: Look = Look {
    back: c(0xF4FBF8),
    card: Color::WHITE,
    text: c(0x161D1C),
    soft: c(0x3F4947),
    line: c(0xBEC9C6),
    main: c(0x006A62),
    on_main: Color::WHITE,
    tint: c(0x9DF2E6),
    on_tint: c(0x00504A),
    serious: c(0xBA1A1A),
};
pub const DARK: Look = Look {
    back: c(0x0E1513),
    card: c(0x1A2120),
    text: c(0xDDE4E1),
    soft: c(0xBEC9C6),
    line: c(0x3F4947),
    main: c(0x81D5CA),
    on_main: c(0x003732),
    tint: c(0x00504A),
    on_tint: c(0x9DF2E6),
    serious: c(0xFFB4AB),
};

pub struct Kit<'a> {
    pub app: &'a App,
    pub look: Look,
    targets: RefCell<Vec<(String, Target)>>,
    layer: u64,
    /// False for what is behind a question.
    live: Cell<bool>,
}

fn bold() -> Font {
    Font { weight: Weight::Semibold, ..Font::DEFAULT }
}

impl<'a> Kit<'a> {
    pub fn new(app: &'a App) -> Self {
        let look = if app.dark { DARK } else { LIGHT };
        Self { app, look, targets: RefCell::default(), layer: layer(app), live: Cell::new(true) }
    }
    pub fn targets(self) -> Vec<(Spot, Target)> {
        let all = self.targets.into_inner();
        let mut count = std::collections::BTreeMap::<String, usize>::new();
        for (label, _) in &all {
            *count.entry(label.clone()).or_default() += 1;
        }
        let mut seen = std::collections::BTreeMap::<String, usize>::new();
        let spot = |(label, target): (String, Target)| {
            let nth = seen.entry(label.clone()).or_default();
            *nth += 1;
            (Spot { layer: self.layer, nth: *nth - 1, of: count[&label], label }, target)
        };
        all.into_iter().map(spot).collect()
    }
    pub fn sleep(&self, now: bool) {
        self.live.set(!now);
    }
    /// Whether the keyboard is at this control.
    fn mark(&self, label: &str, target: Target) -> bool {
        if !self.live.get() {
            return false;
        }
        let mut all = self.targets.borrow_mut();
        let nth = all.iter().filter(|(l, _)| l == label).count();
        all.push((label.to_owned(), target));
        self.app.focus.as_ref().is_some_and(|f| (f.layer, f.label.as_str(), f.nth) == (self.layer, label, nth))
    }
    /// The frame around the control that the keyboard is at.
    fn framed(&self, here: bool, inside: impl Into<El<'a>>, width: Length) -> El<'a> {
        let color = if here { self.look.main } else { Color::TRANSPARENT };
        let border = Border { color, width: 3.0, radius: 12.0.into() };
        let frame = container(inside)
            .padding(3)
            .width(width)
            .style(move |_| container::Style { border, ..container::Style::default() });
        if here { frame.id(Id::new("focus")).into() } else { frame.into() }
    }
    fn button(
        &self,
        label: &str,
        inside: impl Into<El<'a>>,
        width: Length,
        padding: impl Into<Padding>,
        (fill, words): (Option<Color>, Color),
        act: Option<Message>,
    ) -> El<'a> {
        let here = act.as_ref().is_some_and(|m| self.mark(label, Target::Press(m.clone())));
        let look = self.look;
        let off = act.is_none();
        let made = button(inside).width(width).padding(padding).on_press_maybe(act).style(move |_, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let fill = match fill {
                Some(f) if off => Some(f.scale_alpha(0.4)),
                Some(f) => Some(if hovered { f.scale_alpha(0.85) } else { f }),
                None => hovered.then(|| look.line.scale_alpha(0.35)),
            };
            button::Style {
                background: fill.map(Background::Color),
                text_color: words,
                border: Border { radius: 9.0.into(), ..Border::default() },
                ..button::Style::default()
            }
        });
        self.framed(here, made, width)
    }

    // ---- words ----

    pub fn words(&self, t: impl Into<String>, size: f32, color: Color) -> El<'a> {
        text(t.into()).size(size).color(color).into()
    }
    pub fn plain(&self, t: impl Into<String>) -> El<'a> {
        self.words(t, 15.0, self.look.text)
    }
    pub fn note(&self, t: impl Into<String>) -> El<'a> {
        container(self.words(t, 13.0, self.look.soft)).padding([0, 6]).into()
    }
    pub fn heading(&self, t: impl Into<String>) -> El<'a> {
        container(text(t.into()).size(15).font(bold()).color(self.look.main)).padding([0, 6]).into()
    }
    pub fn title(&self, t: impl Into<String>) -> El<'a> {
        text(t.into()).size(24).font(bold()).color(self.look.text).into()
    }

    // ---- groups ----

    /// Rows that belong together.
    pub fn group(&self, title: &str, rows: Vec<El<'a>>, note: &str) -> El<'a> {
        let look = self.look;
        let mut inside = column![];
        for (i, row) in rows.into_iter().enumerate() {
            if i > 0 {
                let line =
                    container(Space::new().height(1).width(Fill)).style(move |_| look.line.scale_alpha(0.6).into());
                inside = inside.push(container(line).padding([0, 14]));
            }
            inside = inside.push(row);
        }
        let card = container(inside).width(Fill).padding(4).style(move |_| container::Style {
            background: Some(look.card.into()),
            border: Border { color: look.line, width: 1.0, radius: 14.0.into() },
            ..container::Style::default()
        });
        let mut all = column![].spacing(6);
        if !title.is_empty() {
            all = all.push(self.heading(title));
        }
        all = all.push(card);
        if !note.is_empty() {
            all = all.push(self.note(note));
        }
        all.into()
    }
    fn two(&self, title: &str, below: &str, color: Color) -> El<'a> {
        let mut words = column![self.words(title, 15.0, color)].spacing(2).width(Fill);
        if !below.is_empty() {
            words = words.push(self.words(below, 13.0, self.look.soft));
        }
        words.into()
    }
    /// A row that says something, or one that leads somewhere.
    pub fn item(&self, title: &str, below: &str, act: Option<Message>) -> El<'a> {
        let words = self.two(title, below, self.look.text);
        match act {
            Some(act) => {
                let inside = row![words, self.words("›", 18.0, self.look.soft)].spacing(10).align_y(Alignment::Center);
                self.button(&format!("{title}\n{below}"), inside, Fill, [8, 10], (None, self.look.text), Some(act))
            }
            None => container(words).padding([11, 13]).into(),
        }
    }
    pub fn go(&self, title: &str, below: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        self.item(title, below, Some(run(act)))
    }
    pub fn say(&self, title: &str) -> El<'a> {
        self.item(title, "", None)
    }
    /// Something that needs attention. The word says it, the colour only helps.
    pub fn alarm(&self, title: &str, below: &str) -> El<'a> {
        let words = self.two(title, below, self.look.serious);
        let sign = text("!").size(20).font(bold()).color(self.look.serious);
        container(row![sign, words].spacing(12).align_y(Alignment::Center)).padding([11, 13]).into()
    }
    pub fn labelled(&self, name: &str, value: &str) -> El<'a> {
        let name = container(self.words(name, 13.0, self.look.soft)).width(Length::FillPortion(2));
        let value = container(self.words(value, 15.0, self.look.text)).width(Length::FillPortion(5));
        container(row![name, value].spacing(12)).padding([10, 13]).into()
    }
    pub fn toggle(&self, title: &str, below: &str, on: bool, act: Option<Message>) -> El<'a> {
        let look = self.look;
        let word = if on { "On" } else { "Off" };
        let state = container(text(word).size(13).color(if on { look.on_tint } else { look.soft }))
            .padding([4, 12])
            .style(move |_| container::Style {
                background: on.then_some(look.tint.into()),
                border: Border { color: if on { look.tint } else { look.soft }, width: 1.0, radius: 12.0.into() },
                ..container::Style::default()
            });
        let inside = row![self.two(title, below, look.text), state].spacing(10).align_y(Alignment::Center);
        self.button(title, inside, Fill, [8, 10], (None, look.text), act)
    }

    // ---- buttons ----

    pub fn main(&self, title: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        let words = container(text(title.to_owned()).size(15).font(bold())).center_x(Fill);
        let act = (!self.app.busy).then(|| run(act));
        self.button(title, words, Fill, [12, 16], (Some(self.look.main), self.look.on_main), act)
    }
    pub fn other(&self, title: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        let words = container(text(title.to_owned()).size(15)).center_x(Fill);
        self.button(
            title,
            words,
            Fill,
            [11, 16],
            (Some(self.look.line.scale_alpha(0.4)), self.look.text),
            Some(run(act)),
        )
    }
    pub fn small(&self, title: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        self.button(
            title,
            text(title.to_owned()).size(14),
            Length::Shrink,
            [6, 12],
            (None, self.look.main),
            Some(run(act)),
        )
    }
    pub fn serious(&self, title: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        self.button(
            title,
            text(title.to_owned()).size(14),
            Length::Shrink,
            [6, 12],
            (None, self.look.serious),
            Some(run(act)),
        )
    }
    /// At the side of the window.
    pub fn tab(
        &self,
        title: &str,
        here: bool,
        width: Length,
        act: impl Fn(&mut App) + Send + Sync + 'static,
    ) -> El<'a> {
        let (fill, words) = if here { (Some(self.look.tint), self.look.on_tint) } else { (None, self.look.text) };
        let label = text(title.to_owned()).size(15);
        self.button(title, if here { label.font(bold()) } else { label }, width, [9, 14], (fill, words), Some(run(act)))
    }

    // ---- fields ----

    fn field_style(&self) -> impl Fn(bool) -> (Background, Border, Color, Color, Color) + 'static {
        let look = self.look;
        move |focused| {
            let color = if focused { look.main } else { look.soft };
            let border = Border { color, width: if focused { 2.0 } else { 1.0 }, radius: 8.0.into() };
            (look.back.into(), border, look.text, look.soft, look.tint)
        }
    }
    /// A line of text. Its name on the page is `id`, and `change` gets what is typed.
    pub fn line_with(
        &self,
        id: &str,
        label: &str,
        hint: &str,
        value: &str,
        change: impl Fn(String) -> Message + 'a,
        enter: Option<Message>,
    ) -> El<'a> {
        self.mark(id, Target::Field(id.into()));
        let style = self.field_style();
        let made = text_input("", value)
            .id(Id::from(id.to_owned()))
            .on_input(change)
            .on_submit_maybe(enter)
            .padding(9)
            .size(15)
            .style(move |_, status| {
                let (background, border, value, placeholder, selection) =
                    style(matches!(status, text_input::Status::Focused { .. }));
                text_input::Style { background, border, icon: value, placeholder, value, selection }
            });
        self.around(label, hint, made)
    }
    fn around(&self, label: &str, hint: &str, field: impl Into<El<'a>>) -> El<'a> {
        let mut all = column![self.words(label, 13.0, self.look.soft), field.into()].spacing(4);
        if !hint.is_empty() {
            all = all.push(self.words(hint, 12.0, self.look.soft));
        }
        container(all).padding([8, 13]).into()
    }
    /// A line of text that is one of the inputs of the page.
    pub fn line(&self, path: &Path, label: &str, hint: &str) -> El<'a> {
        let value = self.app.input(path).as_str().unwrap_or_default().to_owned();
        let to = path.clone();
        self.line_with(&path.join("/"), label, hint, &value, move |t| set_text(&to, t), None)
    }
    pub fn line_of(&self, name: &str, label: &str) -> El<'a> {
        self.line(&vec![name.into()], label, "")
    }
    /// For longer texts.
    pub fn long(&self, path: &Path, label: &str) -> El<'a> {
        let id = path.join("/");
        let Some(content) = self.app.page().and_then(|p| p.editors.get(&id)) else {
            return self.line(path, label, "");
        };
        self.mark(&id, Target::Field(id.clone()));
        let (to, style) = (path.clone(), self.field_style());
        let made = text_editor(content)
            .id(Id::from(id.clone()))
            .on_action(move |action| {
                let (id, to) = (id.clone(), to.clone());
                run(move |app| {
                    let Some(page) = app.page_mut() else { return };
                    let Some(content) = page.editors.get_mut(&id) else { return };
                    content.perform(action.clone());
                    if action.is_edit() {
                        let text = content.text();
                        app.set(&to, if text.trim().is_empty() { Json::Null } else { json!(text) });
                    }
                })
            })
            .padding(9)
            .size(15)
            .height(Length::Shrink)
            .min_height(70.0)
            .style(move |_, status| {
                let (background, border, value, placeholder, selection) =
                    style(matches!(status, text_editor::Status::Focused { .. }));
                text_editor::Style { background, border, placeholder, value, selection }
            });
        self.around(label, "", made)
    }
    /// One of some words. It opens a list that the keyboard can use, too.
    pub fn choice(
        &self,
        title: &str,
        value: &str,
        options: &[(String, String)],
        empty: &str,
        act: impl Fn(&mut App, String) + Send + Sync + 'static,
    ) -> El<'a> {
        let label = options.iter().find(|(v, _)| v == value).map_or(empty, |(_, l)| l.as_str());
        let words = column![self.words(title, 13.0, self.look.soft), self.words(label, 15.0, self.look.text)];
        let inside = row![words.spacing(2).width(Fill), self.words("Change", 13.0, self.look.main)]
            .spacing(10)
            .align_y(Alignment::Center);
        let name = title.to_owned();
        let (title, options, act) = (title.to_owned(), options.to_vec(), std::sync::Arc::new(act));
        let open = run(move |app| {
            app.focus = None;
            app.dialog =
                Some(crate::app::Dialog::Choose { title: title.clone(), options: options.clone(), act: act.clone() });
        });
        self.button(&name, inside, Fill, [8, 10], (None, self.look.text), Some(open))
    }
    /// A choice that is one of the inputs of the page.
    pub fn choice_of(&self, name: &'static str, title: &str, options: &[(&str, &str)]) -> El<'a> {
        let options: Vec<_> = options.iter().map(|(v, l)| ((*v).to_owned(), (*l).to_owned())).collect();
        let value = self.app.get(name).as_str().unwrap_or_default().to_owned();
        self.choice(title, &value, &options, "Choose", move |app, v| {
            app.set(&vec![name.into()], json!(v));
            app.reload();
        })
    }
    pub fn switch(&self, name: &'static str, title: &str, below: &str) -> El<'a> {
        let on = self.app.get(name) == &Json::Bool(true);
        let act = run(move |app| {
            app.set(&vec![name.into()], json!(!on));
            app.reload();
        });
        self.toggle(title, below, on, Some(act))
    }

    // ---- people ----

    /// Always the name; the colour only helps to see at once whose page this is.
    pub fn person(&self, p: &Json, below: &str, act: Option<Message>) -> El<'a> {
        let words = self.two(s(p, "name"), below, self.look.text);
        let inside = row![self.dot(p), words].spacing(12).align_y(Alignment::Center);
        match act {
            Some(act) => {
                let label = format!("{}\n{below}", s(p, "name"));
                self.button(&label, inside, Fill, [8, 10], (None, self.look.text), Some(act))
            }
            None => container(inside).padding([11, 13]).into(),
        }
    }
    pub fn dot(&self, p: &Json) -> El<'a> {
        let first: String = s(p, "name").chars().take(1).flat_map(char::to_uppercase).collect();
        let color = color(s(p, "color"));
        container(text(first).size(15).font(bold()).color(Color::WHITE))
            .center(30)
            .style(move |_| container::Style {
                background: Some(color.into()),
                border: Border { radius: 15.0.into(), ..Border::default() },
                ..container::Style::default()
            })
            .into()
    }
}

pub fn set_text(path: &Path, text: String) -> Message {
    let path = path.clone();
    run(move |app| app.set(&path, if text.is_empty() { Json::Null } else { json!(text) }))
}
/// White letters are easy to read on each of them.
pub fn color(name: &str) -> Color {
    match name {
        "blue" => c(0x1F5FA8),
        "green" => c(0x2E6B32),
        "orange" => c(0x9A4A00),
        "purple" => c(0x6E3FA3),
        "red" => c(0xA8323A),
        "teal" => c(0x006A62),
        "pink" => c(0xA03070),
        "brown" => c(0x6D4C33),
        _ => c(0x4A5A58),
    }
}
