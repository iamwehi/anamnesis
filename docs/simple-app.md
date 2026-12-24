# The simple app (2026-12-24)

Asked for by the user: "radically simplify the app". Nobody opens it several times a day to log doses. Move that to the phone's own reminders, make scanning and asking obvious, and explain the app before asking for an account. **This wins** over docs/widgets-calendar.md, the screen parts of docs/chat.md, and older screen descriptions. docs/accounts.md still holds for accounts.

The app does three things: **keep my health papers in order**, **note how I feel**, and **answer questions about both**. Anything else must not stand in their way. Remove code, screens, texts and tests that no longer serve this; do not hide them.

## Before the account

Three short pages with one picture and one sentence each. They can be swiped or skipped, and "Create an account" and "Sign in" are visible on every page.

1. **Scan your papers.** "Take a photo of a prescription, result or letter. We put it in order."
2. **Ask about your health.** "When was my last blood test? Why was my dose changed?" Shown as a small example chat.
3. **Only you can read it.** "Your records are locked with your face or fingerprint. Not even we can open them."

The first page may also show a symptom; the second example chat includes "When did my headaches start?".

Then the passkey, with the one sentence from accounts.md. After it, one screen: "Scan your first document", with "Later". No other setup, questions or permissions. A permission is asked for only at the moment it is needed.

## Two tabs

**Home**
- Three large buttons at the top, always visible without scrolling: **Scan a document**, **Ask a question**, **How do I feel?**
- **To check**: only if something waits (scan results, suggestions of an agent, a record changed in two places). One entry, one list.
- **My health now**, only when there is something: symptoms of the last 30 days, each with its last strength and a small line chart, and current medicines with their dose. To read and open, nothing to tick. It comes right after To check, with at most three symptoms and three medicines, then "Show all".
- **Coming up**: the next appointment and open follow-ups, at most three.
- An empty Home shows only the three buttons and one line that says what happens after a scan.

**Records**
- One search field and a plain list: Medicines, Conditions, Allergies, Results, Visits and appointments, Vaccinations, Symptoms, Documents. Empty groups are not listed, except Allergies when nobody has asked yet. The health import will later add a group "Steps, sleep and weight" and one entry in Settings; its own session builds both, so keep the list and Settings easy to extend.
- One **Add** button: it opens the list from "Adding by hand" below.

Settings is an icon on Home: Account, Reminders and calendar, Private AI, App lock, Connected AI agents.

## Scanning

- Scan opens the camera at once; "Choose a photo or file" is on that screen.
- Afterwards the app shows what it found in plain words, with the picture beside it. One tap saves everything that is clear. What is unclear is asked one item at a time. Doses, medicines and allergies are always shown before saving, as schema rule 10 demands.
- Then two offers where they fit: "Add reminders" for medicines, and "Add to calendar" for an appointment.

## Symptoms

Added after the user said that the first version was "too minimalistic". Noting a symptom takes at most three taps.

1. **How do I feel?** shows the symptoms used lately as large buttons, then common ones, then "Something else" to type.
2. **How strong?** One 0 to 10 scale with words (none, mild, moderate, severe). Choosing a value saves at once, for now, and shows "Saved" with "Undo".
3. On the same screen, optional: a note, another time, and "It is gone".

- A symptom's page has a chart (week, month, year), the notes, and marks for the days on which a medicine started, changed or stopped. The app draws both and never says that one caused the other.
- "Ask about this" and "Show to a doctor" start from that page. The visit summary includes symptoms.
- No scheduled check-ins inside the app. "Remind me to note this" uses the phone's own reminders, as medicines do, and says only "How do you feel?".
- Missing days stay empty in the chart: never zero, never joined as if measured.
- For signs of an emergency, the fixed local text of the chat applies to typed symptoms and notes too.

## Medicines and reminders

- **No dose logging in the app:** no Take, Skip or Not logged, no daily list, no notifications of our own. The data model, the core and the command line keep intakes, so nothing is lost and agents can still use them.
- A medicine has one button: **Add to reminders**.
  - iOS: repeating reminders in a list "Anamnesis" in the Reminders app.
  - Android: there is no system tasks app that other apps can write to without a cloud account. So: repeating events with an alert in the local "Anamnesis" calendar.
- Before adding, show the exact text, such as "Medicine A, 1 tablet, 8:00", with the choice "Only say: take your medicine". On iOS, say that Apple may copy reminders to iCloud.
- **An old reminder is dangerous.** If a dose or time changes, or a medicine is stopped, update or remove its reminders at once on this phone and say so. Check again at every opening and after every sync. Set an end when the course has one. Never put a dose in a reminder that is unknown or unconfirmed. For schedules that reminders cannot express (tapers, cycles), make one series per step, or say that it is not possible.
- Ticking a reminder does not come back into the app.

Appointments and follow-ups stay as they are in widgets-calendar.md: own calendar, one way, hidden details by default.

## Widget

One widget, small and medium: **Scan**, **Ask**, **How do I feel?**, and in the medium size the next appointment. The dose and symptom widgets and the lock screen widget go away. The privacy rules in widgets-calendar.md still hold.

## Words and looks

- Short everyday words. No "sync", "proposal", "regimen", "collection", "conflict", "agent" outside the settings for agents.
- Large text by default for the three buttons; targets of at least 48 points; one main action per screen; no icon without a word.
- Each app stays native in its own way.

## Check

Each builder walks through these with the largest text size and writes down the number of taps: first opening to first scanned document; asking a question; noting a headache, the first and the second time; adding a reminder for a scanned medicine; stopping a medicine and seeing its reminder go.

## Adding by hand

Added on 2026-12-24, after the user asked for a way to add a record without scanning. It existed, but only behind Records, Add, "Type it in". This wins over the older descriptions above.

- **Home** has a fourth action under the three large ones: **Add a record**, with "Type it in yourself". It is a full-width button, quieter than the other three, and never hidden in a menu or an icon.
- It opens one list at once, "What do you want to add?", with no question about scanning first. The common kinds come first: Medicine, Symptom, Condition, Allergy, Test result, Appointment. "More" holds all other kinds. The last line is "Scan a document instead".
- Records, **Add** opens the same list. Inside a group, such as Allergies, **Add** goes straight to the form, or to a short list if the group has several kinds.
- A form asks for the one thing it needs, usually the name, at the top. Everything else is marked as optional, and **Save** is always reachable, also with the keyboard open at the largest text size.
- After saving, the app shows the new record, with **Undo**. A new medicine or appointment offers its reminder or calendar entry, as after a scan.
- Count the taps from Home to a saved allergy and a saved condition. The goal is three taps and the typing.
