# Widgets, reminders and calendar events (2026-12-23)

> **Changed on 2026-12-24:** no dose tracking in the app, and one widget. [simple-app.md](simple-app.md) wins where this document disagrees.

Requested by the user: app widgets, and reminders and events in the phone's own calendar, with no cloud service. App-side only: no server or core change. The record in Anamnesis is always the truth.

## Calendar and reminders

**No cloud:** no Google, Microsoft or iCloud API and no account. Only the system calendar on the phone: `CalendarContract` on Android, EventKit on iOS.

- **Own calendar.** The app makes a calendar named "Anamnesis" and touches no other.
  - Android: a local calendar (`ACCOUNT_TYPE_LOCAL`), which does not sync.
  - iOS: the local source when the phone has one. If only iCloud or another synced source exists, say so in plain words before writing: events would be copied to that account. The user then chooses to go on with hidden details, or not at all.
- **Off until the user turns it on**, with the permission asked at that moment. Everything else works if it is refused.
- **What goes in:**

| Item | Where | Default |
| --- | --- | --- |
| Appointments with a date | Event, with an alert the day before and 1 hour before | on, once the calendar is enabled |
| Appointments known only by day | All-day event | on |
| Vague ones ("in March"), still to book | iOS: a reminder. Android: an in-app reminder | on |
| Recommendations with a due date | iOS: a reminder in the Reminders app. Android: an all-day event | on |
| Doses and symptom check-ins | The app's own notifications, not the calendar | calendar copy off, can be turned on |

- **Details:** hidden by default ("Health appointment"), because other apps can read calendars. The user can choose to show the clinic, preparation and questions. Never put diagnoses, medicine reasons or notes in.
- **One way.** Changes in Anamnesis update the event; cancelling or deleting removes it. An event the user edits or deletes in the calendar app is left alone, and the app offers to update the appointment. It never changes a record by itself.
- **No duplicates or leftovers.** Keep the link between record and event on the device only. Repeat runs change nothing. Signing out, erasing, or turning the feature off removes the app's calendar, after asking.
- **Notifications** get actions: Take, Skip, Remind me later. An action must work from the lock screen without showing names, and is logged once even if tapped twice.

## Widgets

Android: Glance. iOS: WidgetKit with App Intents.

1. **Today:** next doses with a Take button, and what is left today. Small, medium and large.
2. **Symptom:** quick log for one chosen symptom, 0 to 10.
3. **Next appointment:** date, place and "prepare" items.
4. iOS Lock Screen: next dose time and count only, no names.

- **Privacy:** home-screen widgets show medicine names by default, unless the app lock is on; then they show only times and counts until the user allows names. Lock screens never show names. Nothing in previews or the widget gallery is real data.
- **Data:** a widget never opens the encrypted database or holds its key. The app writes a small snapshot with only what the widget shows, encrypted or under full file protection, and deletes it on sign-out, erase and access ended.
- **Actions** go into a small protected queue that the app applies through the normal repository, or run in the app process. They are logged once, with the time of the tap. If the planned dose has changed since the snapshot, do not log it: open the app and explain.
- **Honest states:** "Open Anamnesis to update" when the snapshot is old. Never show yesterday's doses as today's. A dose with no known amount says "dose unknown". "Not logged" is never shown as skipped.
- Accessible labels, large text, dark mode, and the system's tinted or themed styles.
