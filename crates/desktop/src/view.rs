//! The window: the tabs at the side, one page, and a question in front of it.
use crate::{
    app::{App, Dialog, Message, Phase, run},
    json::{list, n, s},
    kit::{El, Kit, Spot, Target},
    pages::{self, Route},
};
use iced::{
    Alignment, Border, Color, Element, Fill,
    widget::{Id, Space, center, column, container, mouse_area, opaque, row, scrollable, stack},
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
        column![kit.title(p.title.clone()), kit.plain(p.text.clone()), kit.main("OK", close)].spacing(16).into()
    } else if let Some(d) = &app.dialog {
        dialog(kit, d)
    } else {
        // The same shape, so that nothing on the page loses its place when a question opens.
        return stack![base].into();
    };
    // With large text a question can be higher than the window.
    let front = scrollable(container(front).padding(24)).id(Id::new("front")).height(iced::Length::Shrink);
    let card = container(front).max_width(520).style(move |_| container::Style {
        background: Some(look.card.into()),
        border: Border { color: look.line, width: 1.0, radius: 18.0.into() },
        ..container::Style::default()
    });
    let shade = center(opaque(card)).padding(24).style(|_| Color::BLACK.scale_alpha(0.5).into());
    stack![base, opaque(mouse_area(shade))].into()
}

fn dialog<'a>(kit: &Kit<'a>, d: &Dialog) -> El<'a> {
    let close = |app: &mut App| {
        app.dialog = None;
        app.answer.clear();
    };
    match d {
        Dialog::Choose { title, options, act } => {
            let rows = options.iter().map(|(value, label)| {
                let (value, act) = (value.clone(), act.clone());
                let pick = run(move |app| {
                    close(app);
                    act(app, value.clone());
                });
                kit.item(label, "", Some(pick))
            });
            column![kit.title(title.clone()), column(rows), kit.other("Cancel", close)].spacing(14).into()
        }
        Dialog::Ask { title, text, yes, serious, field, act } => {
            let act = act.clone();
            let go = move |app: &mut App| {
                let answer = app.answer.clone();
                close(app);
                act(app, answer);
            };
            let mut all = column![kit.title(title.clone())].spacing(14);
            if !text.is_empty() {
                all = all.push(kit.plain(text.clone()));
            }
            if let Some(label) = field {
                let change = |t: String| run(move |app| app.answer = t.clone());
                all = all.push(kit.line_with("answer", label, "", &kit.app.answer, change, Some(run(go.clone()))));
            }
            let yes = if *serious { kit.serious(yes, go) } else { kit.main(yes, go) };
            all.push(kit.other("Cancel", close)).push(yes).into()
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
    let tabs =
        [("Today", Route::Today), ("People", Route::People), ("Chats", Route::Chats), ("Settings", Route::Settings)];
    for (title, route) in tabs {
        let (here, go) = at(route);
        all.push(kit.tab(title, here, width, go));
    }
    let waiting = app.asks.as_array().map_or(0, Vec::len);
    if waiting > 0 {
        let (here, go) = at(Route::Asks);
        all.push(kit.tab(&format!("Please confirm ({waiting})"), here, width, go));
    }
    let state = kit.note(sync_state(app));
    let look = kit.look;
    if narrow {
        all.push(state);
        let all = row(all).spacing(2).align_y(Alignment::Center).wrap();
        return container(all).width(Fill).padding(8).style(move |_| look.line.scale_alpha(0.25).into()).into();
    }
    let top = container(kit.heading("Anamnesis")).padding([4, 10]);
    let all = column![top, column(all).spacing(2), Space::new().height(Fill), state].spacing(2);
    container(all).width(210).height(Fill).padding(12).style(move |_| look.line.scale_alpha(0.25).into()).into()
}

fn page<'a>(kit: &Kit<'a>) -> El<'a> {
    let app = kit.app;
    let Some(page) = app.page() else { return Space::new().into() };
    let made = pages::view(kit, page);
    let mut head = row![].spacing(10).align_y(Alignment::Center);
    if app.stack.len() > 1 {
        head = head.push(kit.small("‹ Back", App::back));
    }
    let person = page.route.person().and_then(|id| app.person(id));
    if let Some(p) = person {
        head = head.push(kit.dot(p));
    }
    // Whose page this is stands on every page about a person.
    let title = kit.title(made.title.clone());
    head = head.push(match person {
        Some(p) if s(p, "name") != made.title => {
            Element::from(column![title, kit.note(format!("For {}", s(p, "name")))].width(Fill))
        }
        _ => container(title).width(Fill).into(),
    });
    let mut actions = made.actions;
    if !is_narrow(app) {
        for one in actions.drain(..) {
            head = head.push(one);
        }
    }
    let head = column![head].push(match actions.is_empty() {
        true => None,
        false => Some(row(actions).spacing(6).wrap()),
    });
    let body = container(column(made.body).spacing(18).max_width(760)).center_x(Fill).padding([6, 26]);
    let mut all = column![
        container(container(head).max_width(760)).center_x(Fill).padding([16, 26]),
        scrollable(body).id(Id::new("page")).height(Fill).width(Fill),
    ];
    if let Some(bottom) = made.bottom {
        all = all.push(container(container(bottom).max_width(760)).center_x(Fill).padding([10, 26]));
    }
    all.width(Fill).height(Fill).into()
}
