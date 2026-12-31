//! The parts that the pages are made of. Every control says to the kit what it does, in the order in which it is on the
//! page, so all of them work with the keyboard.
use crate::{
    app::{App, Message, Phase, run},
    json::{Path, s},
};
use iced::{
    Alignment, Background, Border, Color, Element, Fill, Font, Length, Settings,
    font::Weight,
    widget::{Id, Space, button, column, container, image, mouse_area, row, scrollable, text, text_editor, text_input},
};
use serde_json::{Value as Json, json};
use std::{
    cell::{Cell, RefCell},
    sync::LazyLock,
};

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

/// The teal of the phone apps on quiet greys. Text on its background always has a contrast of more than 4.5, and the
/// frame of a field one of more than 3.
#[derive(Clone, Copy)]
pub struct Look {
    pub back: Color,
    /// Behind the tabs.
    pub side: Color,
    pub card: Color,
    pub text: Color,
    pub soft: Color,
    /// Between things.
    pub line: Color,
    /// Around what can be filled in or switched.
    pub edge: Color,
    pub main: Color,
    pub on_main: Color,
    pub tint: Color,
    pub on_tint: Color,
    pub serious: Color,
    /// Lines of a chart, in this order. People who see fewer colours can tell them apart, too.
    pub lines: [Color; 2],
}
const fn c(hex: u32) -> Color {
    Color::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}
pub const LIGHT: Look = Look {
    back: c(0xF7F8F8),
    side: c(0xEEF1F0),
    card: Color::WHITE,
    text: c(0x15201E),
    soft: c(0x586664),
    line: c(0xE0E5E4),
    edge: c(0x82908D),
    main: c(0x006A62),
    on_main: Color::WHITE,
    tint: c(0xD5EAE6),
    on_tint: c(0x00504A),
    serious: c(0xB3261E),
    lines: [c(0x008A7A), c(0xB4560A)],
};
pub const DARK: Look = Look {
    back: c(0x111615),
    side: c(0x0C100F),
    card: c(0x1A201F),
    text: c(0xE4EAE8),
    soft: c(0xA1AEAB),
    line: c(0x2B3331),
    edge: c(0x70807C),
    main: c(0x81D5CA),
    on_main: c(0x003732),
    tint: c(0x17403B),
    on_tint: c(0xA9EBE1),
    serious: c(0xFFB4AB),
    lines: [c(0x1F9E92), c(0xD07A2E)],
};

/// The same letters on every system. Where they come from is in `assets/README.md`.
const FACE: Font = Font::with_name("Hanken Grotesk");
const ICONS: Font = Font::with_name("lucide");
fn medium() -> Font {
    Font { weight: Weight::Medium, ..FACE }
}
fn bold() -> Font {
    Font { weight: Weight::Semibold, ..FACE }
}
/// For words in a picture.
pub fn face(strong: bool) -> Font {
    if strong { bold() } else { FACE }
}
pub fn settings() -> Settings {
    let fonts: [&'static [u8]; 4] = [
        include_bytes!("../assets/HankenGrotesk-Regular.ttf"),
        include_bytes!("../assets/HankenGrotesk-Medium.ttf"),
        include_bytes!("../assets/HankenGrotesk-SemiBold.ttf"),
        include_bytes!("../assets/lucide.ttf"),
    ];
    Settings { fonts: fonts.map(Into::into).to_vec(), default_font: FACE, ..Settings::default() }
}

/// The icons in `assets/lucide.ttf`. They only stand beside words.
pub mod icon {
    pub const TODAY: char = '\u{e2b7}';
    pub const PEOPLE: char = '\u{e1a4}';
    pub const CHAT: char = '\u{e116}';
    pub const SETTINGS: char = '\u{e154}';
    pub const CONFIRM: char = '\u{e219}';
    pub const LEFT: char = '\u{e06e}';
    pub const RIGHT: char = '\u{e06f}';
    pub const CHOOSE: char = '\u{e211}';
    pub const ALARM: char = '\u{e193}';
    pub const ADD: char = '\u{e13d}';
    pub const DOCUMENT: char = '\u{e0c9}';
    pub const ALLERGY: char = '\u{e1fe}';
    pub const MEDICINE: char = '\u{e3bd}';
    pub const APPOINTMENT: char = '\u{e063}';
    pub const TIMELINE: char = '\u{e1f5}';
    pub const CARD: char = '\u{e617}';
    pub const SHARE: char = '\u{e1a2}';
    pub const EXPORT: char = '\u{e0b2}';
    pub const SYNCED: char = '\u{e088}';
    pub const NOT_SYNCED: char = '\u{e08d}';
    pub const COMPUTER: char = '\u{e11d}';
    pub const BACKUP: char = '\u{e041}';
    pub const ACCOUNT: char = '\u{e4a3}';
    pub const DEVICES: char = '\u{e163}';
    pub const PROGRAMS: char = '\u{e37f}';
    pub const REMINDERS: char = '\u{e059}';
    pub const ABOUT: char = '\u{e0f9}';
    pub const DONE: char = '\u{e06c}';
    pub const CHARTS: char = '\u{e2a5}';
    pub const SKIPPED: char = '\u{e11c}';
    pub const LARGER: char = '\u{e586}';
    pub const SMALLER: char = '\u{e585}';
}

/// How a button looks.
#[derive(Clone, Copy)]
struct Paint {
    fill: Option<Color>,
    /// While the mouse is on it.
    over: Color,
    words: Color,
    edge: Option<Color>,
}
fn mix(a: Color, b: Color, part: f32) -> Color {
    let one = |a: f32, b: f32| a + (b - a) * part;
    Color::from_rgb(one(a.r, b.r), one(a.g, b.g), one(a.b, b.b))
}

pub struct Kit<'a> {
    pub app: &'a App,
    pub look: Look,
    targets: RefCell<Vec<(String, Target)>>,
    layer: u64,
    /// False for what is behind a question.
    live: Cell<bool>,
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
        let border = Border { color, width: 2.0, radius: 11.0.into() };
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
        padding: [u16; 2],
        paint: Paint,
        act: Option<Message>,
    ) -> El<'a> {
        let here = act.as_ref().is_some_and(|m| self.mark(label, Target::Press(m.clone())));
        let off = act.is_none();
        let made = button(inside).width(width).padding(padding).on_press_maybe(act).style(move |_, status| {
            let over = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let fill = if over { Some(paint.over) } else { paint.fill };
            button::Style {
                background: fill.map(|f| Background::Color(if off { f.scale_alpha(0.4) } else { f })),
                text_color: paint.words,
                border: Border {
                    color: paint.edge.unwrap_or(Color::TRANSPARENT),
                    width: if paint.edge.is_some() { 1.0 } else { 0.0 },
                    radius: 8.0.into(),
                },
                ..button::Style::default()
            }
        });
        self.framed(here, made, width)
    }
    /// A row that can be pressed.
    fn quiet(&self) -> Paint {
        Paint { fill: None, over: self.look.line.scale_alpha(0.5), words: self.look.text, edge: None }
    }
    fn outlined(&self, words: Color) -> Paint {
        let look = self.look;
        Paint {
            fill: Some(look.card),
            over: mix(look.card, words, 0.07),
            words,
            edge: Some(mix(look.line, look.edge, 0.3)),
        }
    }

    // ---- words ----

    pub fn words(&self, t: impl Into<String>, size: f32, color: Color) -> El<'a> {
        text(t.into()).size(size).color(color).into()
    }
    pub fn plain(&self, t: impl Into<String>) -> El<'a> {
        container(self.words(t, 15.0, self.look.text)).padding([0, 3]).into()
    }
    pub fn note(&self, t: impl Into<String>) -> El<'a> {
        container(self.words(t, 13.0, self.look.soft)).padding([0, 3]).into()
    }
    pub fn heading(&self, t: impl Into<String>) -> El<'a> {
        container(text(t.into()).size(15).font(bold()).color(self.look.text)).padding([0, 3]).into()
    }
    pub fn title(&self, t: impl Into<String>) -> El<'a> {
        container(text(t.into()).size(26).font(bold()).color(self.look.text)).padding([0, 3]).into()
    }
    pub fn strong(&self, t: &str) -> El<'a> {
        text(t.to_owned()).size(15).font(medium()).color(self.look.text).into()
    }
    /// What the mouse gets to know about a small thing.
    pub fn bubble(&self, t: &str) -> El<'a> {
        let look = self.look;
        let border = Border { color: look.edge, width: 1.0, radius: 8.0.into() };
        container(self.words(t, 13.0, look.text))
            .padding([6, 10])
            .style(move |_| container::Style {
                background: Some(look.card.into()),
                border,
                ..container::Style::default()
            })
            .into()
    }
    /// A planned dose on one day of a diagram.
    pub fn cell(&self, state: &str, width: Length) -> El<'a> {
        let look = self.look;
        let (fill, edge, sign) = match state {
            "taken" | "logged twice" => (look.main, look.main, look.on_main),
            "conflict" => (look.card, look.serious, look.serious),
            "upcoming" => (look.card, look.line, look.soft),
            "skipped" => (look.side, look.edge, look.text),
            _ => (look.card, look.edge, look.soft),
        };
        let inside: El<'a> = match crate::charts::sign(state) {
            Some(i) => self.icon(i, 11.0, sign),
            // A dot, or it would look like one that nobody logged.
            None if state == "upcoming" => container(Space::new().width(4).height(4))
                .style(move |_| container::Style {
                    background: Some(sign.into()),
                    border: Border { radius: 2.0.into(), ..Border::default() },
                    ..container::Style::default()
                })
                .into(),
            None => Space::new().into(),
        };
        container(inside)
            .width(width)
            .height(18)
            .center_x(width)
            .center_y(18)
            .style(move |_| container::Style {
                background: Some(fill.into()),
                border: Border { color: edge, width: 1.0, radius: 4.0.into() },
                ..container::Style::default()
            })
            .into()
    }
    pub fn icon(&self, icon: char, size: f32, color: Color) -> El<'a> {
        text(icon).size(size).font(ICONS).line_height(1.0).color(color).into()
    }
    /// The icon of the app with its name.
    pub fn brand(&self) -> El<'a> {
        // One handle for all, or the picture is sent to the screen again each time.
        static MARK: LazyLock<image::Handle> =
            LazyLock::new(|| image::Handle::from_bytes(&include_bytes!("../assets/icon.png")[..]));
        // Before it is made smaller, the picture is 128 wide. The corners are rounded at the size on the screen.
        let mark = image(MARK.clone()).width(26).height(26).border_radius(7.0);
        let name = text("Anamnesis").size(16).font(bold()).color(self.look.text);
        row![mark, name].spacing(10).align_y(Alignment::Center).into()
    }

    // ---- groups ----

    fn block(&self, title: &str, rows: Vec<El<'a>>, lines: bool, note: &str) -> El<'a> {
        let look = self.look;
        let mut inside = column![];
        for (i, row) in rows.into_iter().enumerate() {
            if i > 0 && lines {
                let line = container(Space::new().height(1).width(Fill)).style(move |_| look.line.into());
                inside = inside.push(container(line).padding([0, 14]));
            }
            inside = inside.push(row);
        }
        let card = container(inside).width(Fill).padding(4).style(move |_| container::Style {
            background: Some(look.card.into()),
            border: Border { color: look.line, width: 1.0, radius: 14.0.into() },
            ..container::Style::default()
        });
        let mut all = column![].spacing(8);
        if !title.is_empty() {
            all = all.push(self.heading(title));
        }
        // In line with the buttons, which have room for the frame around them.
        all = all.push(container(card).padding([0, 3]));
        if !note.is_empty() {
            all = all.push(self.note(note));
        }
        all.into()
    }
    /// Rows that belong together.
    pub fn group(&self, title: &str, rows: Vec<El<'a>>, note: &str) -> El<'a> {
        self.block(title, rows, true, note)
    }
    /// Fields that belong together. Their own frames keep them apart.
    pub fn fields(&self, title: &str, rows: Vec<El<'a>>, note: &str) -> El<'a> {
        self.block(title, rows, false, note)
    }
    /// Small buttons in a group, in line with the words above them.
    pub fn foot(&self, buttons: Vec<El<'a>>) -> El<'a> {
        container(row(buttons).spacing(4).align_y(Alignment::Center).wrap()).padding([7, 10]).into()
    }
    fn two(&self, title: &str, below: &str, color: Color) -> El<'a> {
        let title = text(title.to_owned()).size(15).font(medium()).color(color);
        let mut words = column![title].spacing(3).width(Fill);
        if !below.is_empty() {
            words = words.push(self.words(below, 13.0, self.look.soft));
        }
        words.into()
    }
    fn row(&self, icon: Option<char>, title: &str, below: &str, act: Option<Message>) -> El<'a> {
        let words = self.two(title, below, self.look.text);
        let icon = icon.map(|i| self.icon(i, 18.0, self.look.main));
        let inside = row![].push(icon).push(words).spacing(14).align_y(Alignment::Center);
        match act {
            Some(act) => {
                let inside = inside.push(self.icon(icon::RIGHT, 16.0, self.look.soft));
                self.button(&format!("{title}\n{below}"), inside, Fill, [9, 10], self.quiet(), Some(act))
            }
            None => container(inside).padding([12, 13]).into(),
        }
    }
    /// A row that says something, or one that leads somewhere.
    pub fn item(&self, title: &str, below: &str, act: Option<Message>) -> El<'a> {
        self.row(None, title, below, act)
    }
    pub fn go(&self, title: &str, below: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        self.row(None, title, below, Some(run(act)))
    }
    pub fn lead(&self, icon: char, title: &str, below: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        self.row(Some(icon), title, below, Some(run(act)))
    }
    /// One of the words in a list to choose from. `here`: the one that is chosen now.
    pub fn option(&self, label: &str, here: bool, act: Message) -> El<'a> {
        let mut inside = row![self.two(label, "", self.look.text)].spacing(14).align_y(Alignment::Center);
        if here {
            inside = inside.push(self.icon(icon::DONE, 17.0, self.look.main));
        }
        self.button(label, inside, Fill, [9, 10], self.quiet(), Some(act))
    }
    /// A sentence, not the name of something.
    pub fn say(&self, words: &str) -> El<'a> {
        container(self.words(words, 15.0, self.look.text)).width(Fill).padding([12, 13]).into()
    }
    /// A planned dose. `state` is what is written down about it, and no judgement.
    pub fn dose(&self, time: &str, name: &str, below: &str, state: &str, act: Option<Message>) -> El<'a> {
        let look = self.look;
        let time_words = text(time.to_owned()).size(15).font(medium()).color(look.soft);
        let mut inside = row![container(time_words).width(46), self.two(name, below, look.text)]
            .spacing(10)
            .align_y(Alignment::Center);
        if !state.is_empty() {
            let done = state == "Taken";
            let (fill, words) = if done { (look.tint, look.on_tint) } else { (look.side, look.soft) };
            let pill = container(text(state.to_owned()).size(13).font(medium()).color(words)).padding([3, 10]);
            inside = inside.push(pill.style(move |_| container::Style {
                background: Some(fill.into()),
                border: Border { radius: 12.0.into(), ..Border::default() },
                ..container::Style::default()
            }));
        }
        match act {
            Some(act) => {
                let inside = inside.push(self.icon(icon::RIGHT, 16.0, look.soft));
                let label = format!("{time}  {name}\n{below}\n{state}");
                self.button(&label, inside, Fill, [9, 10], self.quiet(), Some(act))
            }
            None => container(inside).padding([12, 13]).into(),
        }
    }
    /// Something that needs attention. The words say it, the colour only helps.
    pub fn alarm(&self, title: &str, below: &str) -> El<'a> {
        let words = self.two(title, below, self.look.text);
        let sign = self.icon(icon::ALARM, 18.0, self.look.serious);
        container(row![sign, words].spacing(14).align_y(Alignment::Center)).padding([12, 13]).into()
    }
    pub fn labelled(&self, name: &str, value: &str) -> El<'a> {
        // One size, so that both are on the same line.
        let name = container(self.words(name, 15.0, self.look.soft)).width(Length::FillPortion(2));
        let value = container(self.words(value, 15.0, self.look.text)).width(Length::FillPortion(5));
        container(row![name, value].spacing(12)).padding([10, 13]).into()
    }
    pub fn toggle(&self, title: &str, below: &str, on: bool, act: Option<Message>) -> El<'a> {
        let look = self.look;
        let (fill, edge, knob) =
            if on { (look.main, look.main, look.on_main) } else { (look.card, look.edge, look.edge) };
        let knob = container(Space::new().width(14).height(14)).style(move |_| container::Style {
            background: Some(knob.into()),
            border: Border { radius: 7.0.into(), ..Border::default() },
            ..container::Style::default()
        });
        let side = if on { Alignment::End } else { Alignment::Start };
        let switch = container(knob).width(38).height(22).padding(4).align_x(side).style(move |_| container::Style {
            background: Some(fill.into()),
            border: Border { color: edge, width: 1.0, radius: 11.0.into() },
            ..container::Style::default()
        });
        let word = self.words(if on { "On" } else { "Off" }, 13.0, look.soft);
        let inside = row![self.two(title, below, look.text), word, switch].spacing(10).align_y(Alignment::Center);
        self.button(title, inside, Fill, [9, 10], self.quiet(), act)
    }

    // ---- buttons ----

    /// Before there is a record, the buttons are as wide as the page.
    fn wide(&self) -> bool {
        !matches!(self.app.phase, Phase::Ready)
    }
    fn big(&self, title: &str, paint: Paint, act: Option<Message>) -> El<'a> {
        let words = text(title.to_owned()).size(15).font(medium());
        match self.wide() {
            true => self.button(title, container(words).center_x(Fill), Fill, [11, 18], paint, act),
            false => self.button(title, words, Length::Shrink, [9, 18], paint, act),
        }
    }
    fn solid(&self) -> Paint {
        let look = self.look;
        Paint { fill: Some(look.main), over: mix(look.main, look.text, 0.18), words: look.on_main, edge: None }
    }
    pub fn main(&self, title: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        self.big(title, self.solid(), (!self.app.busy).then(|| run(act)))
    }
    pub fn other(&self, title: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        self.big(title, self.outlined(self.look.text), Some(run(act)))
    }
    /// The answer to a question that cannot be taken back.
    pub fn danger(&self, title: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        let look = self.look;
        let over = mix(look.serious, look.text, 0.18);
        self.big(title, Paint { fill: Some(look.serious), over, words: look.card, edge: None }, Some(run(act)))
    }
    fn little(&self, icon: Option<char>, title: &str, paint: Paint, act: Message) -> El<'a> {
        let icon = icon.map(|i| self.icon(i, 15.0, paint.words));
        let words = text(title.to_owned()).size(14).font(medium());
        let inside = row![].push(icon).push(words).spacing(6).align_y(Alignment::Center);
        self.button(title, inside, Length::Shrink, [6, 12], paint, Some(act))
    }
    pub fn small(&self, title: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        self.little(None, title, self.outlined(self.look.text), run(act))
    }
    pub fn small_with(&self, icon: char, title: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        self.little(Some(icon), title, self.outlined(self.look.text), run(act))
    }
    /// With the icon behind the words, where it points to.
    pub fn small_to(&self, title: &str, icon: char, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        let paint = self.outlined(self.look.text);
        let words = text(title.to_owned()).size(14).font(medium());
        let inside = row![words, self.icon(icon, 15.0, paint.words)].spacing(6).align_y(Alignment::Center);
        self.button(title, inside, Length::Shrink, [6, 12], paint, Some(run(act)))
    }
    /// What most people come to a page for.
    pub fn first(&self, icon: char, title: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        self.little(Some(icon), title, self.solid(), run(act))
    }
    pub fn serious(&self, title: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        self.little(None, title, self.outlined(self.look.serious), run(act))
    }
    pub fn back(&self) -> El<'a> {
        let paint = Paint { words: self.look.soft, ..self.quiet() };
        self.little(Some(icon::LEFT), "Back", paint, run(App::back))
    }
    /// A wide button with an icon, for what a page offers first.
    pub fn start(&self, icon: char, title: &str, act: impl Fn(&mut App) + Send + Sync + 'static) -> El<'a> {
        let words = text(title.to_owned()).size(15).font(medium());
        let inside = row![self.icon(icon, 18.0, self.look.main), words].spacing(12).align_y(Alignment::Center);
        self.button(title, inside, Fill, [13, 14], self.outlined(self.look.text), Some(run(act)))
    }
    /// At the side of the window.
    pub fn tab(
        &self,
        icon: char,
        title: &str,
        here: bool,
        width: Length,
        act: impl Fn(&mut App) + Send + Sync + 'static,
    ) -> El<'a> {
        let look = self.look;
        let (paint, color) = if here {
            (Paint { fill: Some(look.tint), over: look.tint, words: look.on_tint, edge: None }, look.on_tint)
        } else {
            (Paint { over: look.line, ..self.quiet() }, look.soft)
        };
        let words = text(title.to_owned()).size(15).font(if here { bold() } else { medium() });
        let inside = row![self.icon(icon, 17.0, color), words].spacing(11).align_y(Alignment::Center);
        self.button(title, inside, width, [8, 11], paint, Some(run(act)))
    }
    /// What is higher than the window. The bar is thin and beside the page.
    pub fn scroll(&self, id: &'static str, inside: impl Into<El<'a>>) -> scrollable::Scrollable<'a, Message> {
        let look = self.look;
        let bar = scrollable::Scrollbar::new().width(6).scroller_width(6).margin(3);
        scrollable(inside).id(Id::new(id)).direction(scrollable::Direction::Vertical(bar)).style(
            move |theme, status| {
                let still = matches!(status, scrollable::Status::Active { .. });
                let mut style = scrollable::default(theme, status);
                style.vertical_rail.background = None;
                style.vertical_rail.scroller.background =
                    if still { mix(look.line, look.edge, 0.4) } else { look.edge }.into();
                style.vertical_rail.scroller.border = Border { radius: 3.0.into(), ..Border::default() };
                style
            },
        )
    }

    // ---- fields ----

    fn field_style(&self) -> impl Fn(bool) -> (Background, Border, Color, Color, Color) + 'static {
        let look = self.look;
        move |focused| {
            let color = if focused { look.main } else { look.edge };
            let border = Border { color, width: if focused { 2.0 } else { 1.0 }, radius: 8.0.into() };
            (look.card.into(), border, look.text, look.soft, look.tint)
        }
    }
    /// A line of text in a group. Its name on the page is `id`, and `change` gets what is typed.
    pub fn line_with(
        &self,
        id: &str,
        label: &str,
        hint: &str,
        value: &str,
        change: impl Fn(String) -> Message + 'a,
        enter: Option<Message>,
    ) -> El<'a> {
        container(self.line_alone(id, label, hint, value, change, enter)).padding([8, 13]).into()
    }
    /// The same outside of a group.
    pub fn line_alone(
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
            .padding([9, 12])
            .size(15)
            .style(move |_, status| {
                let (background, border, value, placeholder, selection) =
                    style(matches!(status, text_input::Status::Focused { .. }));
                text_input::Style { background, border, icon: value, placeholder, value, selection }
            });
        self.around(label, hint, made)
    }
    fn name_of(&self, field: &str) -> El<'a> {
        text(field.to_owned()).size(13).font(medium()).color(self.look.soft).into()
    }
    fn around(&self, label: &str, hint: &str, field: impl Into<El<'a>>) -> El<'a> {
        let mut all = column![self.name_of(label), field.into()].spacing(6);
        if !hint.is_empty() {
            all = all.push(self.words(hint, 13.0, self.look.soft));
        }
        all.into()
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
            .padding([9, 12])
            .size(15)
            .height(Length::Shrink)
            .min_height(70.0)
            .style(move |_, status| {
                let (background, border, value, placeholder, selection) =
                    style(matches!(status, text_editor::Status::Focused { .. }));
                text_editor::Style { background, border, placeholder, value, selection }
            });
        container(self.around(label, "", made)).padding([8, 13]).into()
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
        let color = if value.is_empty() { self.look.soft } else { self.look.text };
        let words = container(self.words(label, 15.0, color)).width(Fill);
        let inside = row![words, self.icon(icon::CHOOSE, 15.0, self.look.soft)].spacing(10).align_y(Alignment::Center);
        let paint = Paint { edge: Some(self.look.edge), ..self.outlined(self.look.text) };
        let name = title.to_owned();
        let (title, value, options, act) =
            (title.to_owned(), value.to_owned(), options.to_vec(), std::sync::Arc::new(act));
        let open = run(move |app| {
            app.focus = None;
            app.dialog = Some(crate::app::Dialog::Choose {
                title: title.clone(),
                value: value.clone(),
                options: options.clone(),
                act: act.clone(),
            });
        });
        let made = self.button(&name, inside, Fill, [9, 12], paint, Some(open.clone()));
        // The name above it opens the list, too.
        let above = mouse_area(container(self.name_of(&name)).padding([0, 3])).on_press(open);
        column![above, made].spacing(3).padding([5, 10]).into()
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
                let inside = inside.push(self.icon(icon::RIGHT, 16.0, self.look.soft));
                self.button(&label, inside, Fill, [9, 10], self.quiet(), Some(act))
            }
            None => container(inside).padding([12, 13]).into(),
        }
    }
    pub fn dot(&self, p: &Json) -> El<'a> {
        let first: String = s(p, "name").chars().take(1).flat_map(char::to_uppercase).collect();
        let color = color(s(p, "color"));
        container(text(first).size(15).font(bold()).color(Color::WHITE))
            .center(32)
            .style(move |_| container::Style {
                background: Some(color.into()),
                border: Border { radius: 16.0.into(), ..Border::default() },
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
