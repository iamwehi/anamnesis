//! The window: the tabs at the side, one page, and a question in front of it.
use crate::{
    app::{App, Dialog, Message, Phase, run},
    json::{list, n, s},
    kit::{El, Kit, Spot, Target, icon},
    pages::{self, Route},
};
use iced::{
    Alignment, Border, Color, Element, Fill,
    widget::{Space, center, column, container, mouse_area, opaque, row, stack},
};

pub fn view(app: &App) -> Element<'_, Message> {
    draw(&Kit::new(app))
}
/// The controls in their order, for the keyboard.
pub fn targets(app: &App) -> Vec<(Spot, Target)> {
    let kit = Kit::new(app);
    drop(draw(&kit));
    kit.targets()
}

fn draw<'a>(kit: &Kit<'a>) -> El<'a> {
    let app = kit.app;
    kit.sleep(app.dialog.is_some() || app.problem.is_some());
    let body: El<'a> = match &app.phase {
        Phase::Starting => center(kit.plain("Opening your records …")).into(),
        Phase::Failed(p) => {
            let mut rows =
                vec![kit.title(p.title.clone()), kit.plain(p.text.clone()), kit.main("Try again", App::start)];
            // Nothing is wrong with the records if only the keyring is locked.
            if !p.is_keyring() {
                rows.push(kit.other("Clear this computer", pages::ask_erase));
            }
            center(column(rows).spacing(16).max_width(520)).into()
        }
        Phase::Welcome => page(kit),
        Phase::Ready if is_narrow(app) => column![side(kit), page(kit)].into(),
        Phase::Ready => row![side(kit), page(kit)].into(),
    };
    let look = kit.look;
    let base: El<'a> = container(body)
        .width(Fill)
        .height(Fill)
        .style(move |_| container::Style {
            background: Some(look.back.into()),
            text_color: Some(look.text),
            ..container::Style::default()
        })
        .into();
    kit.sleep(false);
    // The problem is in front: a question that failed stays, with what was typed.
    let front = if let Some(p) = &app.problem {
        let close = |app: &mut App| app.problem = None;
        let words = column![kit.title(p.title.clone()), kit.plain(p.text.clone())].spacing(10);
        column![words, answers(vec![kit.main("OK", close)])].spacing(22).into()
    } else if let Some(d) = &app.dialog {
        dialog(kit, d)
    } else {
        // The same shape, so that nothing on the page loses its place when a question opens.
        return stack![base].into();
    };
    // With large text a question can be higher than the window.
    let front = kit.scroll("front", container(front).padding(24)).height(iced::Length::Shrink);
    let card = container(front).max_width(480).style(move |_| container::Style {
        background: Some(look.card.into()),
        border: Border { color: look.line, width: 1.0, radius: 18.0.into() },
        shadow: iced::Shadow {
            color: Color::BLACK.scale_alpha(0.25),
            offset: iced::Vector::new(0.0, 12.0),
            blur_radius: 40.0,
        },
        ..container::Style::default()
    });
    let shade = center(opaque(card)).padding(24).style(|_| Color::BLACK.scale_alpha(0.45).into());
    stack![base, opaque(mouse_area(shade))].into()
}

/// The buttons of a question, at its end. The last one does it.
fn answers<'a>(buttons: Vec<El<'a>>) -> El<'a> {
    container(row(buttons).spacing(4).align_y(Alignment::Center).wrap()).align_right(Fill).into()
}
fn dialog<'a>(kit: &Kit<'a>, d: &Dialog) -> El<'a> {
    let close = |app: &mut App| {
        app.dialog = None;
        app.answer.clear();
    };
    match d {
        Dialog::Choose { title, value: now, options, act } => {
            let rows = options.iter().map(|(value, label)| {
                let (here, value, act) = (value == now, value.clone(), act.clone());
                let pick = run(move |app| {
                    close(app);
                    act(app, value.clone());
                });
                kit.option(label, here, pick)
            });
            column![kit.title(title.clone()), column(rows), answers(vec![kit.other("Cancel", close)])]
                .spacing(16)
                .into()
        }
        Dialog::Ask { title, text, yes, serious, field, act } => {
            let act = act.clone();
            let go = move |app: &mut App| {
                let answer = app.answer.clone();
                close(app);
                act(app, answer);
            };
            let mut all = column![kit.title(title.clone())].spacing(10);
            if !text.is_empty() {
                all = all.push(kit.plain(text.clone()));
            }
            if let Some(label) = field {
                let change = |t: String| run(move |app| app.answer = t.clone());
                all = all.push(kit.line_alone("answer", label, "", &kit.app.answer, change, Some(run(go.clone()))));
            }
            let yes = if *serious { kit.danger(yes, go) } else { kit.main(yes, go) };
            column![all, answers(vec![kit.other("Cancel", close), yes])].spacing(22).into()
        }
    }
}

/// With large text there is no room for the tabs beside the page.
fn is_narrow(app: &App) -> bool {
    app.settings.percent >= 150
}
fn sync_state(app: &App) -> &'static str {
    match s(&app.status, "server").is_empty() {
        true => "Only on this computer",
        false if app.sync_problem.is_some() || !list(&app.status, "problems").is_empty() => "Not in sync",
        false if !app.synced || n(&app.status, "unsent") > 0 => "Not in sync yet",
        false => "In sync",
    }
}
fn side<'a>(kit: &Kit<'a>) -> El<'a> {
    let app = kit.app;
    let narrow = is_narrow(app);
    let width = if narrow { iced::Length::Shrink } else { Fill };
    let first = app.stack.first().map(|p| &p.route);
    let at = |r: Route| (first == Some(&r), move |app: &mut App| app.tab(r.clone()));
    let mut all: Vec<El<'a>> = vec![];
    let tabs = [
        (icon::TODAY, "Today", Route::Today),
        (icon::PEOPLE, "People", Route::People),
        (icon::CHAT, "Chats", Route::Chats),
        (icon::SETTINGS, "Settings", Route::Settings),
    ];
    for (icon, title, route) in tabs {
        let (here, go) = at(route);
        all.push(kit.tab(icon, title, here, width, go));
    }
    let waiting = app.asks.as_array().map_or(0, Vec::len);
    if waiting > 0 {
        let (here, go) = at(Route::Asks);
        all.push(kit.tab(icon::CONFIRM, &format!("Please confirm ({waiting})"), here, width, go));
    }
    let look = kit.look;
    let state = sync_state(app);
    let sign = match state {
        "In sync" => icon::SYNCED,
        "Only on this computer" => icon::COMPUTER,
        _ => icon::NOT_SYNCED,
    };
    let state = row![kit.icon(sign, 15.0, look.soft), kit.words(state, 13.0, look.soft)];
    let state = container(state.spacing(9).align_y(Alignment::Center)).padding([8, 14]);
    if narrow {
        all.push(state.into());
        let all = row(all).spacing(2).align_y(Alignment::Center).wrap();
        return container(all).width(Fill).padding(8).style(move |_| look.side.into()).into();
    }
    let top = container(kit.brand()).padding(iced::Padding::from([10, 12]).bottom(18));
    let all = column![top, column(all), Space::new().height(Fill), state];
    let line = container(Space::new().width(1).height(Fill)).style(move |_| look.line.into());
    row![container(all).width(220).height(Fill).padding(10).style(move |_| look.side.into()), line].into()
}

fn page<'a>(kit: &Kit<'a>) -> El<'a> {
    let app = kit.app;
    let Some(page) = app.page() else { return Space::new().into() };
    let made = pages::view(kit, page);
    let mut head = row![].spacing(12).align_y(Alignment::Center);
    if app.stack.len() > 1 {
        head = head.push(kit.back());
    }
    let person = page.route.person().and_then(|id| app.person(id));
    if let Some(p) = person {
        // Without the way back, in line with what is below.
        let edge = if app.stack.len() > 1 { 0 } else { 3 };
        head = head.push(container(kit.dot(p)).padding(iced::Padding::ZERO.left(edge)));
    }
    // Whose page this is stands on every page about a person.
    let title = match page.route {
        Route::Start => container(kit.brand()).padding([0, 3]).into(),
        _ => kit.title(made.title.clone()),
    };
    head = head.push(match person {
        Some(p) if s(p, "name") != made.title => {
            Element::from(column![title, kit.note(format!("For {}", s(p, "name")))].width(Fill))
        }
        _ => container(title).width(Fill).into(),
    });
    let mut actions = made.actions;
    if !is_narrow(app) {
        head = head.push(row(actions.drain(..)).spacing(2).align_y(Alignment::Center));
    }
    let head = column![head].spacing(8).push(match actions.is_empty() {
        true => None,
        false => Some(row(actions).spacing(6).wrap()),
    });
    // Before there is a record, there is little on a page, and no tabs beside it.
    let width = if matches!(app.phase, Phase::Ready) { 740 } else { 480 };
    let top = if matches!(app.phase, Phase::Ready) || is_narrow(app) { 24 } else { 80 };
    let edges = iced::Padding::from([4, 28]).bottom(32);
    let body = container(column(made.body).spacing(22).max_width(width)).center_x(Fill).padding(edges);
    let mut all = column![
        container(container(head).max_width(width)).center_x(Fill).padding(iced::Padding::from([top, 28]).bottom(18)),
        kit.scroll("page", body).height(Fill).width(Fill),
    ];
    if let Some(bottom) = made.bottom {
        all = all.push(container(container(bottom).max_width(width)).center_x(Fill).padding([12, 28]));
    }
    all.width(Fill).height(Fill).into()
}
