//! The desktop app for Linux, macOS and Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]
mod app;
mod charts;
mod forms;
mod json;
mod kit;
mod pages;
mod programs;
mod reading;
mod talk;
#[cfg(test)]
mod tests;
mod view;

use app::{App, Effect, Message, Setup};
use clap::Parser;
use iced::{
    Event, Subscription, Task, event, keyboard, mouse, system,
    widget::{Id, operation, selector},
};
use std::path::PathBuf;

/// Health records for you and the people you care for.
#[derive(Parser)]
#[command(name = "hl-desktop", version)]
struct Arguments {
    /// Where the data is. The same folder as that of `hl`
    #[arg(long, value_name = "PATH", env = "HL_DATA_DIR")]
    data_dir: Option<PathBuf>,
    #[arg(long, value_name = "ADDRESS", env = "HL_SERVER", default_value = "https://anamnesis.powehi.dev")]
    server: String,
    /// Time zone of this computer, such as Europe/Berlin, if the system does not know it
    #[arg(long, value_name = "ZONE", env = "HL_ZONE")]
    zone: Option<String>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments = Arguments::parse();
    let directory = arguments.data_dir.map_or_else(hl_core::default_directory, Ok)?;
    let directory = std::path::absolute(directory)?;
    let home = std::env::home_dir().ok_or("cannot find your home directory")?;
    let mut setup = Setup::new(directory, arguments.server, home);
    setup.given_zone = arguments.zone;
    iced::application(
        move || {
            let mut app = App::new(setup.clone());
            let first = tasks(&mut app);
            (app, Task::batch([first, system::theme().map(Message::Look)]))
        },
        |app: &mut App, message| {
            app.update(message);
            tasks(app)
        },
        view::view,
    )
    .settings(kit::settings())
    .title("Anamnesis")
    .theme(|app: &App| if app.dark { iced::Theme::Dark } else { iced::Theme::Light })
    .scale_factor(|app: &App| f32::from(app.settings.percent) / 100.0)
    .subscription(|_| {
        Subscription::batch([
            iced::time::every(std::time::Duration::from_secs(2)).map(|_| Message::Tick),
            system::theme_changes().map(Message::Look),
            event::listen_with(|event, status, _| match event {
                // A key that is held down presses a button once.
                Event::Keyboard(keyboard::Event::KeyPressed { repeat: true, key, .. })
                    if !matches!(key, keyboard::Key::Named(keyboard::key::Named::Tab)) =>
                {
                    None
                }
                Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                    Some(Message::Key(key, modifiers, status == event::Status::Ignored))
                }
                Event::Mouse(mouse::Event::ButtonPressed(_)) => Some(Message::Mouse),
                _ => None,
            }),
        ])
    })
    .window_size((1040.0, 780.0))
    .run()?;
    Ok(())
}

fn tasks(app: &mut App) -> Task<Message> {
    Task::batch(app.take_effects().into_iter().map(task))
}
fn task(effect: Effect) -> Task<Message> {
    let page = || Id::new("page");
    match effect {
        Effect::Work(job) => Task::future(async move { tokio_job(job).await }).and_then(Task::done),
        Effect::Focus(Some(id)) => Task::batch([operation::focus(Id::from(id.clone())), show(Id::from(id))]),
        // Whatever had it loses it.
        Effect::Focus(None) => Task::batch([operation::focus(Id::unique()), show(Id::new("focus"))]),
        Effect::Top => operation::snap_to(page(), operation::RelativeOffset::START),
        Effect::End => operation::snap_to_end(page()),
        Effect::Copy(text) => iced::clipboard::write(text),
        Effect::Notify(title, text) => Task::future(async move {
            tokio_job(Box::new(move || {
                let shown = notify_rust::Notification::new().appname("Anamnesis").summary(&title).body(&text).show();
                let failed = shown.is_err();
                app::once(move |app| app.silent = failed)
            }))
            .await
        })
        .and_then(Task::done),
        Effect::OpenFile(title, kinds, then) => Task::future(async move {
            let mut dialog = rfd::AsyncFileDialog::new().set_title(title);
            if !kinds.is_empty() {
                dialog = dialog.add_filter(title, kinds);
            }
            Some(picked(dialog.pick_file().await?, then))
        })
        .and_then(Task::done),
        Effect::SaveFile(title, name, then) => Task::future(async move {
            let dialog = rfd::AsyncFileDialog::new().set_title(title).set_file_name(name);
            Some(picked(dialog.save_file().await?, then))
        })
        .and_then(Task::done),
    }
}
fn picked(file: rfd::FileHandle, then: app::PathThen) -> Message {
    let path = file.path().to_owned();
    app::once(move |app| then(app, path))
}
/// `None` if the program ends. Jobs do not panic to here: `App::with` makes an error of it.
async fn tokio_job<T: Send + 'static>(job: Box<dyn FnOnce() -> T + Send>) -> Option<T> {
    tokio::task::spawn_blocking(job).await.ok()
}
/// Moves the page so that the control that the keyboard is at can be seen.
fn show(id: Id) -> Task<Message> {
    selector::find(id).then(|found| {
        let Some(found) = found else { return Task::none() };
        let (whole, seen) = (found.bounds(), found.visible_bounds());
        match seen {
            Some(seen) if seen.height + 1.0 >= whole.height => Task::none(),
            _ => {
                let to = operation::AbsoluteOffset { x: 0.0, y: (whole.y - 200.0).max(0.0) };
                // Only one of them can be used: the page, or the question in front of it.
                Task::batch(["page", "front"].map(|part| operation::scroll_to(Id::new(part), to)))
            }
        }
    })
}
