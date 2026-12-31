//! What was written down, drawn over time. Like the rest of the app it judges nothing: no range that would be normal, no
//! trend and no score. What cannot be drawn is counted, so that nobody takes a picture for everything.
use crate::{
    app::{Message, Result, read, run},
    json::{capital, day, list, moment, s},
    kit::{El, Kit, Look, icon},
    pages::Route,
};
use hl_mobile::Health;
use iced::{
    Alignment, Border, Event, Fill, Length, Pixels, Point, Rectangle, Renderer, Size, Theme,
    alignment::Vertical,
    mouse,
    widget::{
        Action, Space,
        canvas::{self, Canvas, Frame, Geometry, Path, Stroke},
        column, container, mouse_area, row, text, tooltip,
    },
};
use jiff::{ToSpan, civil::Date};
use serde_json::{Value as Json, json};

const TYPES: [&str; 4] = ["MeasurementRecorded", "TestResultRecorded", "SymptomObserved", "DayContextRecorded"];
/// Entries that are looked at, and rows of numbers under one title.
const MOST: u32 = 5000;
const MOST_ROWS: usize = 100;
/// Four weeks of doses.
const DAYS: i32 = 28;
pub const RANGES: [(&str, &str); 4] =
    [("all", "Everything"), ("30", "Last 30 days"), ("90", "Last 90 days"), ("365", "Last 12 months")];

// ---- what is drawn ----

#[derive(Clone, PartialEq, Debug)]
struct Dot {
    /// Days since 1970, on the clock of the entry.
    x: f64,
    y: f64,
    /// As it was written.
    value: String,
    when: String,
    record: String,
}
#[derive(Clone, PartialEq, Debug)]
struct Line {
    name: String,
    dots: Vec<Dot>,
}
/// One unit and one axis. At most two lines, for which there are colours that everyone can tell apart.
#[derive(Clone, PartialEq, Debug)]
struct Chart {
    title: String,
    unit: String,
    /// The highest value of the scale, if the entries name one.
    scale: Option<f64>,
    lines: Vec<Line>,
}

fn days(date: Date) -> f64 {
    f64::from((date - Date::constant(1970, 1, 1)).get_days())
}
fn date_of(x: f64) -> Date {
    Date::constant(1970, 1, 1).checked_add((x.floor() as i64).days()).unwrap_or(Date::MAX)
}
/// A day or a moment. A year or a month alone has no place on the axis.
fn place(when: &str) -> Option<f64> {
    if when.len() == 10 {
        return hl_core::time::date(when).map(days);
    }
    let at = hl_core::time::local(when.get(..16)?)?;
    Some(days(at.date()) + (f64::from(at.hour()) * 60.0 + f64::from(at.minute())) / 1440.0)
}
fn number(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|v| v.is_finite())
}

#[derive(Default)]
struct Found {
    charts: Vec<(String, Chart)>,
    left_out: usize,
}
impl Found {
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        group: &str,
        title: &str,
        unit: &str,
        scale: &str,
        name: &str,
        value: &str,
        when: &str,
        id: &str,
    ) {
        let (Some(x), Some(y)) = (place(when), number(value)) else {
            self.left_out += 1;
            return;
        };
        // Other units are other charts. Nothing is converted.
        let key = format!("{group}\n{}\n{unit}\n{scale}", title.trim().to_lowercase());
        let at = self.charts.iter().position(|(k, _)| *k == key).unwrap_or_else(|| {
            let (title, unit) = (capital(title.trim()), hl_core::text::unit(unit).to_owned());
            self.charts.push((key, Chart { title, unit, scale: number(scale), lines: vec![] }));
            self.charts.len() - 1
        });
        let lines = &mut self.charts[at].1.lines;
        let same = |l: &Line| l.name.to_lowercase() == name.trim().to_lowercase();
        let at = lines.iter().position(same).unwrap_or_else(|| {
            lines.push(Line { name: name.trim().into(), dots: vec![] });
            lines.len() - 1
        });
        let shown = if when.len() == 10 { day(when) } else { moment(when) };
        lines[at].dots.push(Dot { x, y, value: value.into(), when: shown, record: id.into() });
    }
    fn entry(&mut self, r: &Json) {
        let (data, id, at) = (&r["data"], s(r, "id"), s(&r["at"], "local"));
        // Corrections that contradict each other: nobody has said yet which value is right.
        if !list(r, "versions").is_empty() || r["set_aside"] == true {
            self.left_out += 1;
            return;
        }
        match s(r, "type") {
            "MeasurementRecorded" => {
                for v in list(data, "values") {
                    self.add("measured", s(data, "kind"), s(v, "unit"), "", s(v, "name"), s(v, "value"), at, id);
                }
            }
            "TestResultRecorded" => {
                for v in list(data, "results") {
                    self.add("tested", s(v, "name"), s(v, "unit"), "", "", s(v, "value"), s(data, "taken"), id);
                }
            }
            "SymptomObserved" if !s(data, "severity").is_empty() => {
                let scale = s(data, "scale_max");
                self.add("felt", s(data, "name"), "", scale, "", s(data, "severity"), at, id);
            }
            "DayContextRecorded" => {
                for (name, title, unit) in [("sleep_hours", "Sleep", "h"), ("stress", "Stress", "")] {
                    if !s(data, name).is_empty() {
                        self.add("day", title, unit, "", "", s(data, name), s(data, "day"), id);
                    }
                }
            }
            _ => {}
        }
    }
    fn charts(self) -> Vec<Chart> {
        let mut out = vec![];
        for (_, mut chart) in self.charts {
            for l in &mut chart.lines {
                l.dots.sort_by(|a, b| a.x.total_cmp(&b.x));
            }
            if chart.lines.len() <= 2 {
                out.push(chart);
                continue;
            }
            for line in chart.lines {
                let title = format!("{}: {}", chart.title, line.name);
                out.push(Chart { title, unit: chart.unit.clone(), scale: chart.scale, lines: vec![line] });
            }
        }
        out.sort_by_key(|c| c.title.to_lowercase());
        out
    }
}

/// What the core says for the page.
pub fn content(h: &Health, person: &str) -> Result<Json> {
    let found = read(&h.records(person.into(), TYPES.map(str::to_owned).to_vec(), false, MOST)?);
    let today = read(&h.day(None)?)["date"].clone();
    let last = hl_core::time::date(today.as_str().unwrap_or_default()).unwrap_or(Date::MIN);
    let mut weeks = vec![];
    for back in (0..DAYS).rev() {
        let Ok(date) = last.checked_sub(back.days()) else { continue };
        let all = read(&h.day(Some(date.to_string()))?);
        let mine = list(&all, "people").iter().find(|p| s(&p["person"], "id") == person);
        weeks.push(json!({"date": date.to_string(), "slots": mine.map(|p| p["slots"].clone())}));
    }
    Ok(json!({"records": found["records"], "more": found["more"], "today": today, "weeks": weeks}))
}

// ---- the page ----

pub fn page<'a>(kit: &Kit<'a>, person: &str, c: &Json) -> Vec<El<'a>> {
    let numbers = kit.app.get("numbers") == &Json::Bool(true);
    let range = kit.app.get("range").as_str().and_then(|r| r.parse::<f64>().ok());
    let end = hl_core::time::date(s(c, "today")).map_or(0.0, days) + 1.0;
    let mut found = Found::default();
    // The oldest first, so a line keeps its colour whatever is chosen above.
    for r in list(c, "records").iter().rev() {
        found.entry(&r["record"]);
    }
    let left_out = found.left_out;
    let charts = found.charts();
    let doses = doses(kit, person, list(c, "weeks"), numbers);
    if charts.is_empty() && doses.is_none() {
        let words = "Measurements, test results, symptoms with a strength, sleep and planned doses are drawn here.";
        let mut body = vec![kit.group("", vec![kit.item("There is nothing to draw yet", words, None)], "")];
        body.extend(left_out_note(kit, left_out, false));
        return body;
    }
    let mut body = vec![kit.fields(
        "",
        vec![
            kit.choice_of("range", "Values from", &RANGES),
            kit.switch("numbers", "Show as numbers", "The same values, as a list"),
        ],
        "",
    )];
    let (mut drawn, mut hidden) = (vec![], 0);
    for mut chart in charts {
        if let Some(range) = range {
            for l in &mut chart.lines {
                l.dots.retain(|d| d.x >= end - range && d.x < end);
            }
        }
        if chart.lines.iter().all(|l| l.dots.is_empty()) {
            hidden += 1;
            continue;
        }
        let title = chart.title.clone();
        let rows = if numbers {
            rows(kit, person, &chart)
        } else {
            vec![picture(kit, person, chart, range.map(|r| (end - r, end)))]
        };
        drawn.push(kit.group(&title, rows, ""));
    }
    if drawn.is_empty() && hidden > 0 {
        drawn.push(kit.note("No values were written down in this time."));
    }
    body.extend(drawn);
    body.extend(doses);
    body.extend(left_out_note(kit, left_out, c["more"] == true));
    body
}
fn left_out_note<'a>(kit: &Kit<'a>, left_out: usize, more: bool) -> Option<El<'a>> {
    let mut words = vec![];
    if left_out > 0 {
        let what = if left_out == 1 { "1 value is" } else { &format!("{left_out} values are") };
        words.push(format!(
            "{what} not drawn: not a plain number, without a full date, or corrected in different ways. See the timeline."
        ));
    }
    if more {
        words.push(format!("Only the newest {MOST} entries are drawn."));
    }
    (!words.is_empty()).then(|| kit.note(words.join(" ")))
}
fn with_unit(value: &str, chart: &Chart) -> String {
    match (chart.unit.as_str(), chart.scale) {
        ("", Some(scale)) => format!("{value} of {scale}"),
        ("", None) => value.into(),
        (unit, _) => format!("{value} {unit}"),
    }
}
fn open(person: &str, record: &str) -> Message {
    let route = Route::Entry { person: person.into(), record: record.into() };
    run(move |app| app.go(route.clone()))
}
/// The newest first. Values of one entry are in one row.
fn rows<'a>(kit: &Kit<'a>, person: &str, chart: &Chart) -> Vec<El<'a>> {
    let mut all: Vec<(&Dot, Vec<String>)> = vec![];
    for l in &chart.lines {
        for d in &l.dots {
            let value = with_unit(&d.value, chart);
            let words = if chart.lines.len() > 1 { format!("{} {value}", l.name) } else { value };
            match all.iter_mut().find(|(first, _)| first.record == d.record) {
                Some((_, values)) => values.push(words),
                None => all.push((d, vec![words])),
            }
        }
    }
    all.sort_by(|(a, _), (b, _)| b.x.total_cmp(&a.x));
    let more = all.len() > MOST_ROWS;
    let row = |(d, values): &(&Dot, Vec<String>)| kit.item(&values.join(", "), &d.when, Some(open(person, &d.record)));
    let mut rows: Vec<_> = all.iter().take(MOST_ROWS).map(row).collect();
    if more {
        rows.push(kit.say("Older ones are in the timeline."));
    }
    rows
}
/// The newest values in words, and the lines below. One value alone needs no picture.
fn picture<'a>(kit: &Kit<'a>, person: &str, chart: Chart, window: Option<(f64, f64)>) -> El<'a> {
    let look = kit.look;
    let mut words = row![].spacing(18).align_y(Alignment::Center);
    let mut newest: Option<&Dot> = None;
    for (i, l) in chart.lines.iter().enumerate() {
        let Some(last) = l.dots.last() else { continue };
        if newest.is_none_or(|n| last.x > n.x) {
            newest = Some(last);
        }
        let mut one = row![].spacing(7).align_y(Alignment::Center);
        if chart.lines.len() > 1 {
            // Round and square as in the picture, so the colour is not the only difference.
            let (fill, radius) = (look.lines[i], if i == 0 { 5.0 } else { 2.0 });
            one = one.push(container(Space::new().width(10).height(10)).style(move |_| container::Style {
                background: Some(fill.into()),
                border: Border { radius: radius.into(), ..Border::default() },
                ..container::Style::default()
            }));
            one = one.push(kit.words(l.name.clone(), 13.0, look.soft));
        }
        words = words.push(one.push(kit.strong(&with_unit(&last.value, &chart))));
    }
    let when = newest.map(|d| format!("Last written down: {}", d.when)).unwrap_or_default();
    let mut all = column![words.wrap(), kit.words(when, 13.0, look.soft)].spacing(3);
    if chart.lines.iter().any(|l| l.dots.len() > 1) {
        let plot = Plot { axis: Axis::new(&chart, window), chart, look, person: person.into() };
        all = all.push(Space::new().height(8)).push(Canvas::new(plot).width(Fill).height(200));
    }
    container(all).padding([12, 13]).width(Fill).into()
}

// ---- lines ----

#[derive(Debug, PartialEq)]
struct Axis {
    low: f64,
    high: f64,
    ticks: Vec<f64>,
    digits: usize,
    from: f64,
    to: f64,
    dates: Vec<(f64, String)>,
}
/// 1, 2 or 5 with some zeros, for at most five parts.
fn step(span: f64) -> f64 {
    let raw = span / 5.0;
    let ten = 10f64.powf(raw.log10().floor());
    [1.0, 2.0, 5.0, 10.0].map(|m| m * ten).into_iter().find(|s| *s >= raw * 0.999).unwrap_or(raw)
}
impl Axis {
    fn new(chart: &Chart, window: Option<(f64, f64)>) -> Self {
        let dots = || chart.lines.iter().flat_map(|l| &l.dots);
        let least = |f: fn(&Dot) -> f64| dots().map(f).fold(f64::INFINITY, f64::min);
        let most = |f: fn(&Dot) -> f64| dots().map(f).fold(f64::NEG_INFINITY, f64::max);
        let (mut low, mut high) = (least(|d| d.y), most(|d| d.y));
        if let Some(scale) = chart.scale {
            (low, high) = (low.min(0.0), high.max(scale));
        }
        if high - low < low.abs().max(high.abs()) * 1e-9 || high == low {
            let room = (high.abs() * 0.05).max(1.0);
            (low, high) = (low - room, high + room);
        }
        let step = step(high - low);
        let (first, last) = ((low / step + 1e-9).floor(), (high / step - 1e-9).ceil());
        let ticks: Vec<f64> = (0..=(last - first) as usize).map(|i| (first + i as f64) * step).collect();
        let digits = (-step.log10().floor()).clamp(0.0, 9.0) as usize;
        // Whole days, and never less than one.
        let (from, to) = window.unwrap_or((least(|d| d.x).floor(), most(|d| d.x).floor() + 1.0));
        Self { low: first * step, high: last * step, ticks, digits, from, to, dates: dates(from, to) }
    }
}
/// Words under the axis, at most seven.
fn dates(from: f64, to: f64) -> Vec<(f64, String)> {
    let span = to - from;
    if span <= 2.0 {
        let hour = |i: i32| (from + f64::from(i) * span / 4.0, i);
        return (0..4)
            .map(hour)
            .map(|(x, _)| {
                let hour = (x.fract() * 24.0).round();
                let at = date_of(x).strftime("%-d %b").to_string();
                (x, if hour == 0.0 { at } else { format!("{hour:02}:00") })
            })
            .collect();
    }
    if span <= 100.0 {
        let step = [1.0, 2.0, 7.0, 14.0, 21.0].into_iter().find(|s| span / s <= 7.0).unwrap_or(21.0);
        let count = (span / step).ceil() as usize;
        let at = |i| from + i as f64 * step;
        return (0..count).map(at).map(|x| (x, date_of(x).strftime("%-d %b").to_string())).collect();
    }
    let months = span / 30.44;
    let step = [1, 2, 3, 6, 12, 24, 60, 120, 240].into_iter().find(|s| months / f64::from(*s) <= 6.0).unwrap_or(480);
    let format = if step < 12 { "%b %Y" } else { "%Y" };
    let first = date_of(from);
    let begin = i32::from(first.year()) * 12 + i32::from(first.month()) - 1;
    let mut out = vec![];
    let mut month = begin.div_euclid(step) * step;
    while let Ok(date) = Date::new((month.div_euclid(12)) as i16, (month.rem_euclid(12) + 1) as i8, 1) {
        let x = days(date);
        if x >= to {
            break;
        }
        if x >= from {
            out.push((x, date.strftime(format).to_string()));
        }
        month += step;
    }
    out
}

struct Plot {
    chart: Chart,
    axis: Axis,
    look: Look,
    person: String,
}
const BELOW: f32 = 24.0;
const ABOVE: f32 = 8.0;
impl Plot {
    fn area(&self, size: Size) -> Rectangle {
        let widest = self.axis.ticks.iter().map(|t| self.tick(*t).len()).max().unwrap_or(1);
        let left = widest as f32 * 7.5 + 10.0;
        Rectangle::new(
            Point::new(left, ABOVE),
            Size::new((size.width - left - 8.0).max(1.0), size.height - ABOVE - BELOW),
        )
    }
    fn tick(&self, value: f64) -> String {
        // Without a minus before zero.
        format!("{:.*}", self.axis.digits, value + 0.0)
    }
    fn at(&self, area: Rectangle, x: f64, y: f64) -> Point {
        let a = &self.axis;
        let (x, y) = ((x - a.from) / (a.to - a.from), (y - a.low) / (a.high - a.low));
        Point::new(area.x + x as f32 * area.width, area.y + (1.0 - y as f32) * area.height)
    }
    /// The entry closest to the mouse from left to right, so nobody has to hit a dot.
    fn nearest(&self, bounds: Rectangle, cursor: mouse::Cursor) -> Option<&Dot> {
        let mouse = cursor.position_in(bounds)?;
        let area = self.area(bounds.size());
        let away = |d: &Dot| {
            let at = self.at(area, d.x, d.y);
            ((at.x - mouse.x).abs(), (at.y - mouse.y).abs())
        };
        let dots = self.chart.lines.iter().flat_map(|l| &l.dots);
        dots.min_by(|a, b| {
            let (a, b) = (away(a), away(b));
            a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
        })
    }
    fn write(&self, frame: &mut Frame, words: String, at: Point, x: text::Alignment, strong: bool) {
        frame.fill_text(canvas::Text {
            content: words,
            position: at,
            color: if strong { self.look.text } else { self.look.soft },
            size: Pixels(12.0),
            font: crate::kit::face(strong),
            align_x: x,
            align_y: Vertical::Center,
            ..canvas::Text::default()
        });
    }
    fn dot(&self, frame: &mut Frame, line: usize, at: Point, size: f32) {
        let shape = |size: f32| {
            if line == 0 {
                Path::circle(at, size)
            } else {
                let corner = Point::new(at.x - size, at.y - size);
                Path::rounded_rectangle(corner, Size::new(size * 2.0, size * 2.0), 1.5.into())
            }
        };
        frame.fill(&shape(size + 2.0), self.look.card);
        frame.fill(&shape(size), self.look.lines[line]);
    }
    fn says(&self, frame: &mut Frame, area: Rectangle, near: &Dot) {
        let x = self.at(area, near.x, near.y).x;
        let down = Path::line(Point::new(x, area.y), Point::new(x, area.y + area.height));
        frame.stroke(&down, Stroke::default().with_width(1.0).with_color(self.look.edge));
        let mut words = vec![];
        for (i, l) in self.chart.lines.iter().enumerate() {
            for d in l.dots.iter().filter(|d| d.record == near.record && d.x == near.x) {
                self.dot(frame, i, self.at(area, d.x, d.y), 5.0);
                let value = with_unit(&d.value, &self.chart);
                words.push(if self.chart.lines.len() > 1 { format!("{value}  {}", l.name) } else { value });
            }
        }
        let widest = words.iter().chain([&near.when]).map(|w| w.chars().count()).max().unwrap_or(0);
        let size = Size::new(widest as f32 * 7.0 + 20.0, (words.len() + 1) as f32 * 17.0 + 12.0);
        // Beside the line, on the side where there is room.
        let right = x + 10.0;
        let left = if right + size.width > area.x + area.width { (x - 10.0 - size.width).max(0.0) } else { right };
        let corner = Point::new(left, area.y);
        let card = Path::rounded_rectangle(corner, size, 8.0.into());
        frame.fill(&card, self.look.card);
        frame.stroke(&card, Stroke::default().with_width(1.0).with_color(self.look.edge));
        let line = |i: usize| Point::new(corner.x + 10.0, corner.y + 14.5 + i as f32 * 17.0);
        let below = words.len();
        for (i, w) in words.into_iter().enumerate() {
            self.write(frame, w, line(i), text::Alignment::Left, true);
        }
        self.write(frame, near.when.clone(), line(below), text::Alignment::Left, false);
    }
}
impl canvas::Program<Message> for Plot {
    /// The entry that the mouse is at.
    type State = Option<String>;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let Event::Mouse(event) = event else { return None };
        let near = self.nearest(bounds, cursor);
        if let (mouse::Event::ButtonPressed(mouse::Button::Left), Some(d)) = (event, near) {
            return Some(Action::publish(open(&self.person, &d.record)).and_capture());
        }
        let now = near.map(|d| format!("{} {}", d.record, d.x));
        (*state != now).then(|| {
            *state = now;
            Action::request_redraw()
        })
    }
    fn draw(
        &self,
        _: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let area = self.area(bounds.size());
        for t in &self.axis.ticks {
            let y = self.at(area, self.axis.from, *t).y;
            let across = Path::line(Point::new(area.x, y), Point::new(area.x + area.width, y));
            frame.stroke(&across, Stroke::default().with_width(1.0).with_color(self.look.line));
            self.write(&mut frame, self.tick(*t), Point::new(area.x - 8.0, y), text::Alignment::Right, false);
        }
        for (x, words) in &self.axis.dates {
            let x = self.at(area, *x, self.axis.low).x;
            // The last one would not fit.
            if x + words.len() as f32 * 6.5 <= bounds.width {
                let at = Point::new(x, area.y + area.height + 14.0);
                self.write(&mut frame, words.clone(), at, text::Alignment::Left, false);
            }
        }
        for (i, l) in self.chart.lines.iter().enumerate() {
            let points: Vec<Point> = l.dots.iter().map(|d| self.at(area, d.x, d.y)).collect();
            let path = Path::new(|b| {
                for (i, p) in points.iter().enumerate() {
                    if i == 0 { b.move_to(*p) } else { b.line_to(*p) }
                }
            });
            let pen = Stroke::default()
                .with_width(2.0)
                .with_color(self.look.lines[i])
                .with_line_cap(canvas::LineCap::Round)
                .with_line_join(canvas::LineJoin::Round);
            frame.stroke(&path, pen);
            // Dots that touch each other would only hide the line. The last one always shows.
            let room = points.len() as f32 * 14.0 <= area.width;
            for (n, p) in points.iter().enumerate() {
                if room || n + 1 == points.len() {
                    self.dot(&mut frame, i, *p, 4.0);
                }
            }
        }
        if let Some(near) = self.nearest(bounds, cursor) {
            self.says(&mut frame, area, near);
        }
        vec![frame.into_geometry()]
    }
    fn mouse_interaction(&self, _: &Self::State, bounds: Rectangle, cursor: mouse::Cursor) -> mouse::Interaction {
        if cursor.is_over(bounds) { mouse::Interaction::Pointer } else { mouse::Interaction::default() }
    }
}

// ---- doses ----

/// One planned time of a plan. A day without this dose has no cell.
struct Times {
    key: (String, String, usize),
    medicine: String,
    time: String,
    cells: Vec<Option<Json>>,
}
fn times(weeks: &[Json]) -> Vec<Times> {
    let mut all: Vec<Times> = vec![];
    for (i, one) in weeks.iter().enumerate() {
        let mut today: Vec<(String, String)> = vec![];
        for r in list(one, "slots") {
            let slot = &r["slot"];
            let plan = (s(slot, "regimen").to_owned(), crate::json::hour(s(slot, "planned")));
            let nth = today.iter().filter(|p| **p == plan).count();
            today.push(plan.clone());
            let key = (plan.0, plan.1, nth);
            let at = all.iter().position(|t| t.key == key).unwrap_or_else(|| {
                all.push(Times { key, medicine: String::new(), time: String::new(), cells: vec![None; weeks.len()] });
                all.len() - 1
            });
            // On the clock of this computer, as on the other pages.
            all[at].time = crate::json::hour(s(slot, "local"));
            all[at].medicine = slot["medicine_name"].as_str().unwrap_or("Unknown medicine").to_owned();
            all[at].cells[i] = Some(json!({
                "id": s(slot, "id"), "state": s(r, "state"), "date": s(one, "date"), "when": moment(s(slot, "local"))
            }));
        }
    }
    all.sort_by_key(|t| (t.medicine.to_lowercase(), t.time.clone()));
    all
}
fn doses<'a>(kit: &Kit<'a>, person: &str, weeks: &[Json], numbers: bool) -> Option<El<'a>> {
    let all = times(weeks);
    if all.is_empty() {
        return None;
    }
    let title = "Planned doses, last 4 weeks";
    if numbers {
        return Some(kit.group(title, all.iter().map(|t| in_words(kit, t)).collect(), ""));
    }
    let look = kit.look;
    let mut grid = column![].spacing(6);
    let mut seen: Vec<String> = ["taken", "skipped", "not logged"].map(str::to_owned).to_vec();
    for t in &all {
        let mut cells = row![].spacing(3).align_y(Alignment::Center).width(Fill);
        for cell in &t.cells {
            let Some(cell) = cell else {
                cells = cells.push(Space::new().width(Fill).height(18));
                continue;
            };
            let state = s(cell, "state");
            if !seen.iter().any(|k| k == state) {
                seen.push(state.into());
            }
            let route =
                Route::SlotOf { person: person.into(), slot: s(cell, "id").into(), date: s(cell, "date").into() };
            let made = mouse_area(kit.cell(state, Fill))
                .interaction(mouse::Interaction::Pointer)
                .on_press(run(move |app| app.go(route.clone())));
            let words = format!("{}\n{}", capital(state), s(cell, "when"));
            cells = cells.push(tooltip(made, kit.bubble(&words), tooltip::Position::Top).gap(4));
        }
        let name = column![kit.strong(&t.medicine), kit.words(t.time.clone(), 13.0, look.soft)];
        grid = grid.push(row![container(name).width(150), cells].spacing(12).align_y(Alignment::Center));
    }
    // A date for each week.
    let mut below = row![].spacing(3).width(Fill);
    for week in weeks.chunks(7) {
        let date = hl_core::time::date(s(&week[0], "date"));
        let words = date.map(|d| d.strftime("%-d %b").to_string()).unwrap_or_default();
        below = below.push(container(kit.words(words, 12.0, look.soft)).width(Length::FillPortion(week.len() as u16)));
    }
    grid = grid.push(row![Space::new().width(150), below].spacing(12));
    let mut key = row![].spacing(18).align_y(Alignment::Center);
    for state in &seen {
        let one = row![kit.cell(state, Length::Fixed(18.0)), kit.words(capital(state), 13.0, look.soft)];
        key = key.push(one.spacing(7).align_y(Alignment::Center));
    }
    let inside = column![grid, key.wrap().vertical_spacing(6)].spacing(14);
    Some(kit.group(title, vec![container(inside).padding([13, 13]).width(Fill).into()], ""))
}
/// How many were taken, and the days of everything else.
fn in_words<'a>(kit: &Kit<'a>, t: &Times) -> El<'a> {
    let cells: Vec<&Json> = t.cells.iter().flatten().collect();
    let mut lines = vec![];
    for state in ["taken", "skipped", "not logged", "logged twice", "conflict", "upcoming"] {
        let days: Vec<String> = cells
            .iter()
            .filter(|c| s(c, "state") == state)
            .filter_map(|c| hl_core::time::date(s(c, "date")))
            .map(|d| d.strftime("%-d %b").to_string())
            .collect();
        if !days.is_empty() {
            lines.push(format!("{} ({}): {}", capital(state), days.len(), days.join(", ")));
        }
    }
    kit.item(&format!("{}, {}", t.medicine, t.time), &lines.join("\n"), None)
}

/// The icon that goes with a state, so that the colour is not the only difference.
pub fn sign(state: &str) -> Option<char> {
    match state {
        "taken" => Some(icon::DONE),
        "skipped" => Some(icon::SKIPPED),
        "logged twice" => Some(icon::ADD),
        "conflict" => Some(icon::ALARM),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: &str, local: &str, data: Json) -> Json {
        json!({"type": kind, "id": local, "at": {"local": local}, "data": data})
    }
    #[test]
    fn only_what_belongs_together_is_in_one_chart() {
        let mut found = Found::default();
        let pressure = |high: &str, low: &str| {
            json!({"kind": "blood pressure", "values": [
                {"name": "systolic", "value": high, "unit": "mmHg"}, {"name": "diastolic", "value": low, "unit": "mmHg"}]})
        };
        let weight =
            |v: &str, unit: &str| json!({"kind": "Weight", "values": [{"name": "weight", "value": v, "unit": unit}]});
        found.entry(&record("MeasurementRecorded", "2027-01-02T08:00:00", pressure("130", "85")));
        found.entry(&record("MeasurementRecorded", "2027-01-01T08:00:00", pressure("120", "80")));
        found.entry(&record("MeasurementRecorded", "2027-01-01T08:00:00", weight("70.5", "kg")));
        found.entry(&record("MeasurementRecorded", "2027-01-02T08:00:00", weight("155", "lb")));
        let charts = found.charts();
        let titles: Vec<_> = charts.iter().map(|c| (c.title.as_str(), c.unit.as_str(), c.lines.len())).collect();
        assert_eq!(titles, [("Blood pressure", "mmHg", 2), ("Weight", "kg", 1), ("Weight", "lb", 1)]);
        assert_eq!(charts[0].lines[0].dots.iter().map(|d| d.y).collect::<Vec<_>>(), [120.0, 130.0]);
    }
    #[test]
    fn what_has_no_place_is_counted() {
        let mut found = Found::default();
        let result = |taken: &str, value: &str| json!({"name": "Blood", "taken": taken, "results": [{"name": "CRP", "value": value, "unit": "mg/L"}]});
        for (taken, value) in [("2027-01-01", "<5"), ("2027-01", "4"), ("2027-01-03", "6.1")] {
            found.entry(&record("TestResultRecorded", "2027-02-01T08:00:00", result(taken, value)));
        }
        let mut conflict = record("TestResultRecorded", "2027-02-01T08:00:00", result("2027-01-04", "7"));
        conflict["versions"] = json!([{}, {}]);
        found.entry(&conflict);
        assert_eq!(found.left_out, 3);
        assert_eq!(found.charts()[0].lines[0].dots.len(), 1);
    }
    #[test]
    fn an_axis_holds_every_value() {
        let chart = |ys: &[f64], scale| Chart {
            title: String::new(),
            unit: String::new(),
            scale,
            lines: vec![Line {
                name: String::new(),
                dots: ys
                    .iter()
                    .enumerate()
                    .map(|(i, y)| Dot {
                        x: 20_000.0 + i as f64 * 9.0,
                        y: *y,
                        value: String::new(),
                        when: String::new(),
                        record: String::new(),
                    })
                    .collect(),
            }],
        };
        for ys in [&[70.5, 71.2][..], &[5.0], &[0.0, 0.0], &[-3.0, 40000.0], &[0.001, 0.0023], &[98.6, 98.6, 98.6]] {
            let a = Axis::new(&chart(ys, None), None);
            assert!(ys.iter().all(|y| *y >= a.low && *y <= a.high), "{ys:?} {a:?}");
            assert!((2..=8).contains(&a.ticks.len()), "{a:?}");
        }
        let a = Axis::new(&chart(&[3.0, 4.0], Some(10.0)), None);
        assert_eq!((a.low, a.high), (0.0, 10.0));
        for span in [1.0, 2.0, 3.0, 30.0, 90.0, 101.0, 365.0, 4000.0, 30000.0] {
            let found = dates(20_000.0, 20_000.0 + span);
            assert!((1..=8).contains(&found.len()), "{span}: {found:?}");
        }
    }
}
