//! One chat about one person. It lives as long as its page, and its text is nowhere else unless the history is on.
use crate::{
    app::{App, Problem, read},
    json::{self, s, strings},
    reading::{self, DocumentText},
};
use hl_mobile::Conversation;
use serde_json::{Value as Json, json};
use std::sync::Arc;

pub struct Line {
    pub from_user: bool,
    pub text: String,
    pub cards: Vec<String>,
}
/// A document whose text waits here until the user sends it.
#[derive(Clone)]
pub struct Paper {
    pub name: String,
    pub content: DocumentText,
}
#[derive(Default)]
pub struct Talk {
    pub person: String,
    pub lines: Vec<Line>,
    /// All cards, as they are now.
    pub cards: Json,
    /// What is being answered.
    pub sending: Option<String>,
    pub paper: Option<Paper>,
    pub reading: bool,
    /// The document that is being answered.
    sent: Option<Paper>,
    pub problem: Option<Problem>,
    /// The private entries that this chat may read.
    pub shared: Vec<String>,
    open: Option<Arc<Conversation>>,
    /// The number of the newest message. A stopped one gets no answer.
    turn: u64,
}

impl Talk {
    pub fn new(person: &str) -> Self {
        Self { person: person.into(), ..Self::default() }
    }
    #[cfg(test)]
    pub fn rehearsed(person: &str, with: Arc<Conversation>) -> Self {
        Self { open: Some(with), ..Self::new(person) }
    }
    pub fn close(&mut self) {
        if let Some(open) = self.open.take() {
            open.stop(u64::MAX);
        }
    }
    pub fn card(&self, id: &str) -> Option<&Json> {
        json::list(&self.cards, "cards").iter().find(|c| s(c, "id") == id)
    }
}

impl App {
    /// The chat of a page, if the page is still there.
    fn talk(&mut self, page: u64) -> Option<&mut Talk> {
        self.stack.iter_mut().find(|p| p.id == page)?.talk.as_mut()
    }
    fn here(&self) -> Option<(u64, &Talk)> {
        // A card is changed on a page above the chat.
        self.stack.iter().rev().find_map(|p| Some((p.id, p.talk.as_ref()?)))
    }

    pub fn say(&mut self) {
        let text = self.text("message");
        if text.is_empty() || self.here().is_none_or(|(_, talk)| talk.sending.is_some()) {
            return;
        }
        self.set(&vec!["message".into()], Json::Null);
        self.send(text, None);
    }
    /// Reads a document of the record on this computer. Its text goes nowhere before [`App::suggest`].
    pub fn read_document(&mut self, page: u64, person: String, record: String) {
        if let Some(talk) = self.talk(page) {
            talk.reading = true;
        }
        self.with(
            move |h| {
                let entry = read(&h.record(person.clone(), record.clone())?);
                let content = reading::read(&zeroize::Zeroizing::new(h.file(person, record)?))?;
                Ok(Paper { name: s(&entry["record"]["data"], "name").into(), content })
            },
            move |app, paper| {
                let Some(talk) = app.talk(page) else { return };
                talk.reading = false;
                match paper {
                    Ok(paper) => talk.paper = Some(paper),
                    Err(p) => talk.problem = Some(p),
                }
            },
        );
    }
    /// The user has seen the text and wants entries from it.
    pub fn suggest(&mut self) {
        let Some((page, talk)) = self.here() else { return };
        if talk.sending.is_some() || talk.paper.as_ref().is_none_or(|p| p.content.text.is_empty()) {
            return;
        }
        let Some(paper) = self.talk(page).and_then(|t| t.paper.take()) else { return };
        self.send(format!("Suggest entries from “{}”.", paper.name), Some(paper));
    }
    fn send(&mut self, text: String, paper: Option<Paper>) {
        let Some((page, talk)) = self.here() else { return };
        let (mine, person, open) = (talk.turn + 1, talk.person.clone(), talk.open.clone());
        if let Some(talk) = self.talk(page) {
            talk.sent = paper.clone();
            talk.turn = mine;
            talk.sending = Some(text.clone());
            talk.problem = None;
        }
        // The chat is opened first, on its own: "Stop" may come before the message goes out.
        let ready = move |app: &mut App, open: Result<Arc<Conversation>, Problem>| {
            let open = match open {
                Ok(open) => open,
                Err(p) => return app.not_said(page, mine, text, p),
            };
            let Some(talk) = app.talk(page) else { return open.stop(u64::MAX) };
            let open = talk.open.get_or_insert(open).clone();
            if talk.turn != mine {
                return;
            }
            let (question, say) = (text.clone(), text);
            app.with(
                move |_| {
                    let said = read(&match paper {
                        Some(paper) => open.suggest(mine, paper.name, paper.content.text)?,
                        None => open.say(mine, say)?,
                    });
                    Ok((said, read(&open.cards()?)))
                },
                move |app, result| match result {
                    Err(p) => app.not_said(page, mine, question, p),
                    Ok((said, cards)) => {
                        let Some(talk) = app.talk(page) else { return };
                        talk.cards = cards;
                        if talk.turn != mine {
                            return;
                        }
                        talk.sending = None;
                        talk.sent = None;
                        talk.lines.push(Line { from_user: true, text: question, cards: vec![] });
                        let line =
                            Line { from_user: false, text: s(&said, "text").into(), cards: strings(&said, "cards") };
                        talk.lines.push(line);
                        if let Some(why) = said["not_kept"].as_str() {
                            talk.problem = Some(Problem::new("This chat was not kept", &json::sentence(why)));
                        }
                        app.effect(crate::app::Effect::End);
                        app.refresh();
                    }
                },
            );
        };
        match open {
            Some(open) => ready(self, Ok(open)),
            None => self.with(move |h| Ok(h.clone().open_chat(person)?), ready),
        }
        self.effect(crate::app::Effect::End);
    }
    /// The question comes back, to be sent again.
    fn not_said(&mut self, page: u64, mine: u64, text: String, why: Problem) {
        let Some(talk) = self.talk(page) else { return };
        if talk.turn != mine {
            return;
        }
        talk.sending = None;
        talk.problem = Some(why);
        self.give_back(page, text);
    }
    fn give_back(&mut self, page: u64, text: String) {
        if let Some(talk) = self.talk(page)
            && let Some(paper) = talk.sent.take()
        {
            talk.paper = Some(paper);
            return;
        }
        if let Some(p) = self.stack.iter_mut().find(|p| p.id == page)
            && s(&p.inputs, "message").is_empty()
        {
            p.inputs["message"] = json!(text);
        }
    }
    pub fn stop(&mut self) {
        let Some(page) = self.page().map(|p| p.id) else { return };
        let Some(talk) = self.talk(page) else { return };
        let Some(text) = talk.sending.take() else { return };
        let (stopped, open) = (talk.turn, talk.open.clone());
        talk.turn += 1;
        self.give_back(page, text);
        if let Some(open) = open {
            self.work(move || open.stop(stopped), |_, ()| {});
        }
    }

    /// Something that the user does with a card or an entry of the chat.
    pub fn in_talk(
        &mut self,
        act: impl FnOnce(&Conversation) -> Result<(), hl_mobile::Failure> + Send + 'static,
        then: impl FnOnce(&mut App) + Send + 'static,
    ) {
        let Some((page, talk)) = self.here() else { return };
        let Some(open) = talk.open.clone() else { return };
        self.write(
            move |_| {
                let done = act(&open);
                // Also after a refusal: the card says why.
                Ok((done.map_err(Problem::from), read(&open.cards()?)))
            },
            move |app, (done, cards)| {
                if let Some(talk) = app.talk(page) {
                    talk.cards = cards;
                }
                match done {
                    Ok(()) => then(app),
                    Err(p) => app.problem = Some(p),
                }
            },
        );
    }
    pub fn share_private(&mut self, record: String, line: String) {
        // The page before this one is the chat.
        let Some(page) = self.stack.iter().rev().find(|p| p.talk.is_some()).map(|p| p.id) else { return };
        let Some(talk) = self.talk(page) else { return };
        let (open, person) = (talk.open.clone(), talk.person.clone());
        self.write(
            move |h| {
                let open = match open {
                    Some(open) => open,
                    None => h.clone().open_chat(person)?,
                };
                open.share(record)?;
                Ok(open)
            },
            move |app, open| {
                if let Some(talk) = app.talk(page) {
                    talk.open.get_or_insert(open);
                    talk.shared.push(line);
                }
                app.back();
            },
        );
    }
}
