#!/usr/bin/env python3
"""Drives the installed apps on a running emulator and checks what they do.

    cargo build --manifest-path e2e/Cargo.toml
    e2e/run.py demo                 # the demo's main flows
    e2e/run.py real --host PROGRAM  # the real debug app with a real server and another phone

It erases the data of the app it tests, puts widgets on the home screen, and sets the emulator's clock and screen lock
while it runs. Use an emulator made for tests. Screenshots go to e2e/screens. The exit code is the number of failed steps.
The real app uses its software passkey. Not covered: the phone's own passkeys, which need a server with a domain that
names this app.
"""
import argparse, datetime, os, re, subprocess, sys, tempfile, time
import xml.etree.ElementTree as ET
from pathlib import Path

SCREENS = Path(__file__).resolve().parent / "screens"
SDK = os.environ.get("ANDROID_HOME", os.path.expanduser("~/Library/Android/sdk"))


class Failed(Exception):
    pass


def check(ok, what):
    if not ok:
        raise Failed(what)


class Phone:
    def __init__(self, serial, app):
        self.adb_command, self.app, self.taps = [f"{SDK}/platform-tools/adb", "-s", serial], app, 0

    def adb(self, *args):
        return subprocess.run([*self.adb_command, *args], capture_output=True, timeout=90).stdout

    def sh(self, command):
        return self.adb("shell", command).decode(errors="replace").strip()

    def nodes(self):
        for _ in range(5):
            self.sh("rm -f /data/local/tmp/ui.xml; uiautomator dump /data/local/tmp/ui.xml")
            try:
                root = ET.fromstring(self.adb("exec-out", "cat /data/local/tmp/ui.xml"))
            except ET.ParseError:
                time.sleep(1)
                continue
            found = []
            for n in root.iter("node"):
                box = tuple(map(int, re.findall(r"\d+", n.get("bounds"))))
                # Widgets have both: what is seen, and what a screen reader says.
                found += [(t, box, n.get("class")) for t in dict.fromkeys([n.get("text"), n.get("content-desc")]) if t] or [("", box, n.get("class"))]
            if any("isn't responding" in t for t, _, _ in found):  # a slow emulator, not the app
                self.tap_at(next(b for t, b, _ in found if t == "Wait"))
                continue
            return found
        return []

    def texts(self):
        return [t for t, _, _ in self.nodes() if t]

    def shows(self, text):
        return any(text in t for t in self.texts())

    def find(self, text):
        nodes = [(t, b) for t, b, _ in self.nodes() if t]
        return next((n for n in nodes if n[0] == text), None) or next((n for n in nodes if text in n[0]), None)

    def wait(self, text, seconds=40):
        end = time.time() + seconds
        while time.time() < end:
            if n := self.find(text):
                return n
            time.sleep(0.4)
        raise Failed(f"no {text!r} on the screen; it shows: {' | '.join(self.texts())}")

    def tap_at(self, b):
        self.taps += 1
        self.sh(f"input tap {(b[0] + b[2]) // 2} {(b[1] + b[3]) // 2}")
        time.sleep(0.8)

    def tap(self, text):
        self.tap_at(self.wait(text)[1])

    def tap_lowest(self, start):
        """The button, where the title of the page has the same words."""
        self.tap_at(max((b for t, b, _ in self.nodes() if t.startswith(start)), key=lambda b: b[1]))

    def scroll(self, text):
        """Down until the whole text is above the bottom bar, or the page ends."""
        before = None
        for _ in range(14):
            n = self.find(text)
            if n and (n[1][3] < 2150 or n == before):
                return n
            before = n
            self.sh("input swipe 540 1600 540 900 900")
            time.sleep(0.7)
        raise Failed(f"no {text!r} on this page; it ends with: {' | '.join(self.texts())}")

    def scroll_tap(self, text):
        self.tap_at(self.scroll(text)[1])

    def press(self, text):
        """The button at the end of a page whose title has the same words."""
        for _ in range(8):
            boxes = [b for t, b, _ in self.nodes() if t.startswith(text)]
            if len(boxes) > 1 and max(b[1] for b in boxes) < 2150:
                return self.tap_lowest(text)
            self.sh("input swipe 540 1600 540 900 900")
            time.sleep(0.7)
        raise Failed(f"no button {text!r} below the title; it shows: {' | '.join(self.texts())}")

    def fill(self, index, text):
        self.tap_at([n for n in self.nodes() if n[2] == "android.widget.EditText"][index][1])
        self.sh("input keyevent KEYCODE_MOVE_END; input keyevent " + "67 " * 60)
        for i, word in enumerate(text.split(" ")):  # A slow emulator loses keys when all come at once.
            self.sh(f"input text {'%s' if i else ''}{word}")
        for _ in range(20):
            # In this field: a tap on a covered field lands on the keyboard and types into the one before.
            shown = [t.strip() for t, _, kind in self.nodes() if kind == "android.widget.EditText"]
            if shown[index:index + 1] == [text]:
                return check(self.above_keyboard(), "no keyboard is seen while typing")
            time.sleep(0.5)
        raise Failed(f"field {index} does not show what was typed: {text!r}; the fields show: {shown}")

    def above_keyboard(self):
        """The field that is typed in can be seen whole. True when there is a keyboard."""
        time.sleep(1)
        top = re.search(r"type=ime frame=\[0,(\d+)\]\[\d+,\d+\][^\n]*? visible=true", self.sh("dumpsys window"))
        if not top:
            return False
        self.sh("uiautomator dump /data/local/tmp/ui.xml")
        for n in ET.fromstring(self.adb("exec-out", "cat /data/local/tmp/ui.xml")).iter("node"):
            if n.get("focused") == "true" and n.get("class") == "android.widget.EditText":
                box = list(map(int, re.findall(r"\d+", n.get("bounds"))))
                check(box[3] <= int(top[1]) and box[3] - box[1] > 40, f"the keyboard (from {top[1]}) covers the field {box}: {self.texts()}")
                return True
        raise Failed(f"the field that is typed in is not on the screen: {self.texts()}")

    def lowest_fields(self, pages=8):
        """Down the whole page: the lowest field on each screenful is the one that a keyboard would cover."""
        typed = 0
        for _ in range(pages):
            boxes = [b for _, b, kind in self.nodes() if kind == "android.widget.EditText" and b[3] < 2330 and b[3] - b[1] > 40]
            if boxes:
                self.tap_at(max(boxes, key=lambda b: b[1]))
                typed += self.above_keyboard()
                self.back()  # Closes the keyboard, or the list of a field with choices.
            self.sh("input swipe 1060 1700 1060 900 900")
            time.sleep(0.7)
        check(typed, f"no field was typed in: {self.texts()}")

    def back(self):
        self.sh("input keyevent 4")
        time.sleep(0.8)

    def shot(self, name):
        path = SCREENS / f"{name}.png"
        path.write_bytes(self.adb("exec-out", "screencap", "-p"))
        subprocess.run(["sips", "-Z", "1200", str(path)], capture_output=True)

    def start(self):
        self.sh(f"am start -W -n {self.app}/app.anamnesis.MainActivity")

    def stop(self):
        self.sh(f"am force-stop {self.app}")

    def restart(self):
        self.stop()
        self.start()

    def leave_and_return(self):
        """Coming back makes the app sync, on the same screen."""
        self.sh("input keyevent 3")
        time.sleep(1)
        self.start()

    def fresh(self):
        self.sh("settings put global window_animation_scale 0; settings put global transition_animation_scale 0; settings put global animator_duration_scale 0")
        self.sh("svc power stayon true; input keyevent 224; wm dismiss-keyguard; cmd statusbar collapse")
        self.sh(f"pm clear {self.app}")
        self.sh("logcat -c")
        self.start()

    def settings(self):
        self.home()
        self.tap("Settings")

    def home(self):
        """The demo keeps its data in memory, so there the way back is by hand."""
        if self.app.endswith(".demo"):
            self.leave_and_return()
            for _ in range(6):
                if self.shows("How do I feel?") and self.shows("Settings"):
                    # To the top: what lies under the title bar is listed too, but cannot be tapped.
                    return self.sh("input swipe 1060 900 1060 2000 150; sleep 1; input swipe 1060 900 1060 2000 150; sleep 1")
                self.back()
                self.start()
        else:
            self.restart()
        self.wait("How do I feel?")

    def rows(self, table, columns, where):
        """Rows of the phone's calendar storage, as other apps read them."""
        out = self.sh(f"content query --uri content://com.android.calendar/{table} --projection {':'.join(columns)} --where \"{where}\"")
        # A value may have commas and line breaks in it, so each one ends where the next name begins.
        form = ", ".join(f"{c}=(.*?)" for c in columns)
        return [dict(zip(columns, m.groups())) for m in re.finditer(rf"Row: \d+ {form}(?=\nRow: |\Z)", out, re.S)]

    def calendars(self):
        name = "Anamnesis Demo" if self.app.endswith(".demo") else "Anamnesis"
        return self.rows("calendars", ["_id", "name", "account_type", "calendar_displayName"], f"calendar_displayName='{name}'")

    def events(self):
        found = self.calendars()
        check(len(found) < 2, f"calendars of the app: {found}")
        if not found:  # An unused calendar is removed.
            return []
        check(found[0]["account_type"] == "LOCAL", "the calendar is not a local one")
        return self.rows("events", ["_id", "title", "eventLocation", "description", "dtstart", "dtend", "allDay", "eventTimezone", "rrule"], f"calendar_id={found[0]['_id']} AND deleted=0")

    def clock(self, at=None):
        at = at or datetime.datetime.now(datetime.timezone.utc)
        self.sh(f"settings put global auto_time 0; cmd alarm set-time {int(at.timestamp() * 1000)}")
        time.sleep(5)  # The system tells every app about it.

    def add_widget(self, name):
        """Through the launcher, as a person does it."""
        self.sh("input keyevent 3; sleep 1; input keyevent 3; sleep 1; input swipe 540 1330 540 1330 1500")
        self.tap("Widgets")
        self.wait("Search")
        self.scroll_tap(name)
        time.sleep(1)
        self.scroll_tap("Scan a document, ask a question")
        self.tap("Add")
        time.sleep(2)

    def empty_home(self):
        """The launcher starts again without widgets."""
        self.sh("pm clear $(cmd shortcut get-default-launcher | grep -o '{[^/]*' | tr -d '{'); input keyevent 3")
        time.sleep(6)

    def on_home(self, text):
        """Looks for it on each page of the home screen."""
        self.sh("input keyevent 3; sleep 1; input keyevent 3; sleep 1")
        for _ in range(4):
            if n := self.find(text):
                return n
            self.sh("input swipe 900 1330 150 1330 200; sleep 1")
        raise Failed(f"no {text!r} on the home screen; its last page shows: {' | '.join(self.texts())}")

    def check_alive(self):
        check(self.sh(f"pidof {self.app}"), "the app is not running")
        # Only our own process: on a busy machine the emulator's Bluetooth service crashes by itself.
        # A native crash gives the last 15 letters of the name, a Java crash the whole name.
        log = self.sh("logcat -d").splitlines()
        crash = [l for l in log if "Fatal signal" in l and f"({self.app[-15:]})" in l or "AndroidRuntime" in l and f"Process: {self.app}," in l]
        check(not crash, f"crash: {crash[:2]}")


class Host:
    """The other phone, the agent and the server (src/main.rs)."""

    def __init__(self, program):
        self.process = subprocess.Popen([program], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)
        self.url = self.read("ready ")[-1].split()[1]
        self.port = self.url.rsplit(":", 1)[1]

    def read(self, end):
        lines = []
        for line in self.process.stdout:
            lines.append(line.rstrip())
            if line.startswith("failed "):
                raise Failed(f"host: {line.strip()}")
            if line.startswith(end):
                return lines
        raise Failed("the host program ended")

    def do(self, command):
        self.process.stdin.write(command + "\n")
        return self.read("done ")

    def facts(self):
        return [l for l in self.do("show") if l.startswith("record ")]

    def close(self):
        self.process.stdin.close()
        self.process.wait(20)


class Steps:
    def __init__(self, phone, prefix):
        self.phone, self.prefix, self.failed = phone, prefix, []

    only = []

    def run(self, name, action):
        if self.only and not any(part in name for part in self.only):
            return
        try:
            action()
            self.phone.check_alive()
            print(f"ok      {name}", flush=True)
        except (Failed, subprocess.TimeoutExpired, StopIteration, IndexError) as e:
            self.failed.append(name)
            print(f"FAILED  {name}: {e}", flush=True)
            self.phone.shot(f"{self.prefix}-failed-{len(self.failed)}")


def demo(p):
    s = Steps(p, "demo")
    HIDDEN = "Health appointment"
    counts = {}

    def large():
        p.sh("settings put system font_scale 2.0")
        time.sleep(6)  # The page is made again, which takes a while on a busy computer.

    def normal():
        p.sh("settings put system font_scale 1.0")
        time.sleep(6)

    def allow(*names):
        time.sleep(1.5)
        for name in names:
            if p.shows(name):
                return p.tap(name)

    def sign_up(shots=""):
        p.fresh()
        for i, title in enumerate(["Scan your papers", "Ask about your health", "Only you can read it"]):
            p.wait(title)
            check(p.shows("Create an account") and p.shows("Sign in"), f"the buttons are not on page {i + 1}")
            p.shot(f"demo-01-intro-{i + 1}{shots}")
            p.sh("input swipe 900 900 150 900 200")
            time.sleep(1)
        p.taps = 0
        p.tap("Create an account")
        p.wait("only key to your records")
        p.shot(f"demo-02-passkey{shots}")
        p.scroll_tap("Continue")
        p.wait("asks for your fingerprint")

    def scan(shots=""):
        """From the camera to the records, with the invented paper."""
        allow("While using the app")
        p.wait("Choose a photo or file")
        p.shot(f"demo-04-camera{shots}")
        p.scroll_tap("Use an invented paper")
        p.wait("Can you read it well?")
        p.shot(f"demo-05-page{shots}")
        p.scroll_tap("Yes, read it")
        p.wait("We found this", 60)
        p.shot(f"demo-06-found{shots}")
        p.scroll_tap("Save")
        p.wait("Please check this")
        p.wait("We could not read the dose")
        p.shot(f"demo-07-dose{shots}")

    def first_scan_large():
        large()
        sign_up("-large")
        p.tap("OK")
        p.wait("Scan your first document", 60)
        p.shot("demo-03-first-scan-large")
        p.scroll_tap("Scan a document")
        scan("-large")
        p.scroll_tap("Save")
        p.wait("Now in your records")
        p.shot("demo-08-saved-large")
        counts["first opening to first scanned document"] = p.taps
        p.scroll_tap("Done")
        p.wait("Ask a question")
        check(p.shows("Scan a document"), "one of the two buttons is not in sight with the largest text")
        p.shot("demo-09-home-large")

    def question_large():
        p.taps = 0
        p.tap("Ask a question")
        p.wait("What leaves this phone")
        p.scroll_tap("Turn on the chat")
        p.wait("What would you like to know?")
        p.scroll_tap("Why was my dose lowered?")
        if not p.shows("Based on these records"):
            p.tap("Send")
        p.wait("Based on these records")
        p.shot("demo-10-answer-large")
        counts["asking the first question"] = p.taps
        p.home()

    def feel_large():
        """The first time with a common word, the second time with what was used before."""
        for time_, count in [("first", "noting a headache, the first time"), ("second", "noting a headache, the second time")]:
            p.home()
            p.taps = 0
            p.tap("How do I feel?")
            p.scroll_tap("Headache")
            p.wait("How strong is it now?")
            p.scroll_tap("5, Moderate" if time_ == "first" else "3, Mild")
            p.wait("Saved")
            counts[count] = p.taps
            p.shot(f"demo-25-strength-{time_}-large")
        p.scroll_tap("Undo")
        p.home()
        p.scroll("5 of 10, moderate, today")
        p.shot("demo-25-health-now-large")

    def symptom_page():
        p.home()
        p.scroll_tap("Dizziness")
        p.wait("Strength by day")
        p.shot("demo-26-symptom")
        p.scroll_tap("Remind me to note this")
        p.wait("never says which")
        p.tap("Add to reminders")
        allow("Allow")
        time.sleep(3)
        check([r["rrule"] for r in p.events() if r["title"] == "How do you feel?"] == ["FREQ=DAILY"], f"events: {p.events()}")
        p.scroll_tap("Remind me to note this")
        p.tap("Remove the reminder")
        time.sleep(3)
        check(not [r for r in p.events() if r["title"] == "How do you feel?"], "the reminder is still there")

    def change_dose_empty():
        """Cancelling the passkey sheet leads back to the same place."""
        normal()
        sign_up()
        p.tap("CANCEL")
        p.wait("only key to your records")
        p.scroll_tap("Continue")
        p.tap("OK")
        p.wait("Scan your first document", 60)
        p.shot("demo-03-first-scan")
        p.scroll_tap("Scan a document")
        scan()

    def reminders():
        # As on a phone where the calendar was never opened: Android lets such an app hear nothing.
        p.sh("am force-stop com.google.android.calendar")
        large()
        time.sleep(3)
        fields = [n for n in p.nodes() if n[2] == "android.widget.EditText"]
        check(fields, "there is no field for the dose")
        p.fill(0, "1")
        p.fill(1, "capsule")
        p.back()  # closes the keyboard
        p.scroll_tap("Save")
        p.wait("Now in your records")
        p.shot("demo-08-saved")
        p.taps = 0
        p.scroll_tap("Add to reminders")
        p.wait("Placebex, 1 capsule, 8:00")
        p.shot("demo-11-reminder-large")
        p.press("Add to reminders")
        allow("Allow")
        p.wait("Now in your records")
        counts["adding a reminder for a scanned medicine"] = p.taps
        p.scroll("Your reminders cannot ring yet")
        p.shot("demo-11-calendar-silent-large")
        time.sleep(4)
        rows = p.events()
        check(sorted(r["title"] for r in rows) == ["Placebex, 1 capsule"] * 2, f"events: {rows}")
        check(all(r["rrule"].startswith("FREQ=DAILY;UNTIL=") and r["dtend"] == "NULL" for r in rows), f"rules: {rows}")
        for row in rows:
            check([a["minutes"] for a in p.rows("reminders", ["event_id", "minutes"], f"event_id={row['_id']}")] == ["0"], "no alert at the time")
        for _ in range(3):
            p.leave_and_return()
        time.sleep(3)
        check(p.events() == rows, "another run changed the reminders")

    def edited_then_changed():
        """The person moves one reminder in another app, then the dose changes here."""
        normal()
        p.scroll_tap("Done")
        row = p.events()[0]
        p.sh(f"content update --uri content://com.android.calendar/events/{row['_id']} --bind dtstart:l:{int(row['dtstart']) + 1_800_000}")
        p.leave_and_return()
        time.sleep(3)
        moved = next(r for r in p.events() if r["_id"] == row["_id"])
        check(int(moved["dtstart"]) == int(row["dtstart"]) + 1_800_000, f"the person's change is gone: {moved}")
        medicine()
        p.scroll_tap("Change")
        p.wait("Save")
        p.scroll("Dose")
        p.fill(first_dose_field(), "2")
        p.back()
        p.scroll_tap("Save")
        time.sleep(4)
        titles = {r["title"] for r in p.events()}
        check(titles == {"Placebex, 2 capsule"}, f"an old dose is still in the calendar: {titles}")
        p.wait("Reminders were changed: Placebex")
        p.shot("demo-12-reminder-changed")
        p.home()

    def first_dose_field():
        fields = [n[0] for n in p.nodes() if n[2] == "android.widget.EditText"]
        return next(i for i, t in enumerate(fields) if t.strip() == "1")

    def medicine():
        p.home()
        p.tap("Records")
        p.tap("Medicines")
        p.scroll_tap("Placebex")
        p.wait("Taking now")

    def time_zone():
        zone = p.sh("getprop persist.sys.timezone")
        other = "Asia/Tokyo" if zone != "Asia/Tokyo" else "Asia/Dubai"
        # The app is not open. The system tells it.
        p.sh("input keyevent 3")
        p.sh(f"cmd alarm set-timezone {other}")
        try:
            time.sleep(12)
            rows = p.events()
            check({r["eventTimezone"] for r in rows} == {other} and len(rows) == 2, f"after the journey: {rows}")
        finally:
            p.sh(f"cmd alarm set-timezone {zone}")
            time.sleep(8)
        p.start()

    def alert():
        """The calendar app rings with the text that was chosen."""
        p.sh(f"input keyevent 3; pm grant com.google.android.calendar android.permission.POST_NOTIFICATIONS; pm grant com.google.android.calendar android.permission.READ_CALENDAR; pm grant com.google.android.calendar android.permission.WRITE_CALENDAR")
        p.home()
        p.scroll_tap("Open the calendar")
        time.sleep(8)
        p.shot("demo-13-calendar-app")
        p.sh("input keyevent 3; sleep 2")
        p.start()
        p.home()
        check(not p.shows("Your reminders cannot ring yet"), "the calendar was opened, but the app still warns")
        now = datetime.datetime.now()
        eight = now.replace(hour=19, minute=59, second=30, microsecond=0)
        p.clock(eight.astimezone())
        try:
            time.sleep(60)
            shown = p.sh("dumpsys notification --noredact | grep -E 'android.title|android.text'")
            p.sh("cmd statusbar expand-notifications; sleep 2")
            p.shot("demo-13-alert")
            p.sh("cmd statusbar collapse")
            check("Placebex, 2 capsule" in shown, f"no alert at 20:00: {shown[:400]}")
        finally:
            p.clock()

    def stop_large():
        large()
        time.sleep(3)
        medicine()
        p.home()
        p.taps = 0
        p.tap("Records")
        p.tap("Medicines")
        p.scroll_tap("Placebex")
        p.scroll_tap("Stop")
        p.wait("It is not advice")
        p.scroll_tap("Save")
        p.wait("Reminders were removed: Placebex")
        counts["stopping a medicine and seeing its reminder go"] = p.taps
        p.shot("demo-14-stopped-large")
        time.sleep(2)
        check(not p.calendars(), "the calendar with the old reminders is still there")
        normal()

    def tabs():
        p.home()
        p.shot("demo-15-home")
        p.tap("Records")
        p.wait("Search your records")
        p.shot("demo-15-records")
        for group, text in [("Medicines", "Examplol"), ("Allergies", "Samplicillin"), ("Visits and appointments", "Dr Example"), ("Symptoms", "Dizziness"), ("Documents", "Prescription")]:
            p.scroll_tap(group)
            p.scroll(text)
            p.back()
        p.tap("Add")
        p.wait("What do you want to add?")
        p.shot("demo-15-add")
        p.back()

    def by_hand():
        """From Home to a saved record, at the largest text. Save has to be in reach with the keyboard open."""
        large()
        try:
            for kind, name in [("Allergy or reaction", "Peanut"), ("Condition", "Hay fever")]:
                p.home()
                p.taps = 0
                p.scroll_tap("Add a record")
                p.scroll_tap(kind)
                time.sleep(1)
                check(p.above_keyboard(), "the keyboard is not open for the one thing that is needed")
                p.fill(0, name)
                p.taps -= 1  # Only the script taps the field.
                p.shot(f"demo-19-type-{name.split()[0].lower()}")
                p.tap("Save")
                p.wait("Now in your records")
                counts[f"adding by hand: {kind.lower()}"] = p.taps
                p.shot(f"demo-19-saved-{name.split()[0].lower()}")
            p.tap("Undo")
            p.wait("Add a record")
            p.tap("Records")
            p.scroll_tap("Allergies")
            p.scroll("Peanut")
            p.back()
            p.scroll_tap("Conditions")
            time.sleep(1)
            check(not p.shows("Hay fever"), "Undo left the condition")
        finally:
            normal()

    def open_chat():
        p.tap("Ask a question")
        time.sleep(3)
        if p.shows("What leaves this phone"):  # Asked once. Another step may have done it.
            p.scroll_tap("Turn on the chat")
            time.sleep(2)

    def keyboard():
        """With the largest text, on every page with a text field."""
        large()
        try:
            fields()
        finally:
            normal()

    def fields():
        p.home()
        p.tap("Records")
        time.sleep(1)
        p.fill(0, "Exam")
        p.back()
        for form in ["Condition", "Medicine"]:
            p.home()
            p.tap("Records")
            p.tap("Add")
            time.sleep(1)
            p.scroll_tap(form)
            time.sleep(1)
            p.lowest_fields()
        p.home()
        p.tap("How do I feel?")
        p.scroll_tap("Something else")
        p.wait("What do you feel?")
        p.fill(0, "Itch")
        p.home()
        p.tap("How do I feel?")
        p.scroll_tap("Headache")
        p.scroll_tap("3, Mild")
        p.scroll("Note")
        p.lowest_fields(3)
        p.home()
        open_chat()
        p.fill(0, "Why was my dose lowered?")
        p.tap("Send")
        p.wait("Based on these records")
        p.tap("Earlier chats")
        p.tap("More options")
        p.tap("Rename")
        time.sleep(1)
        p.fill(0, "Dose")
        p.back()
        p.tap("Save")
        p.wait("Dose")
        p.settings()
        p.scroll_tap("AI agents")
        p.tap("Add an AI agent")
        allow("While using the app")
        p.scroll("Or type the code")
        p.lowest_fields(2)
        p.home()
        p.scroll_tap("Dizziness")
        p.scroll_tap("Show to a doctor")
        time.sleep(2)
        p.scroll("Used in the file only")
        p.lowest_fields(2)

    def to_check():
        p.home()
        p.tap("waiting for you")
        p.wait("Suggested by Desk assistant")
        p.shot("demo-16-to-check")
        p.tap("Suggested by Desk assistant")
        p.scroll("Note from Desk assistant")
        p.shot("demo-16-agent-note")
        p.scroll_tap("Save")
        p.wait("Now in your records")
        p.scroll_tap("Done")

    def ask(question):
        p.fill(0, question)
        p.tap("Send")

    def chat():
        p.home()
        open_chat()
        p.wait("The answers are written in advance")
        ask("What about my mood?")
        p.wait("Share 1 sensitive record with the AI?")
        for choice in ["Low mood", "Share for just this answer", "Share for this chat", "Don’t share"]:
            check(p.shows(choice), f"no {choice!r}: {p.texts()}")
        p.shot("demo-17-chat-approval")
        # Turning the phone makes the screen again. The question must still be there.
        p.sh("settings put system accelerometer_rotation 0; settings put system user_rotation 1")
        time.sleep(3)
        p.wait("Share for just this answer")
        p.sh("settings put system user_rotation 0")
        time.sleep(3)
        p.tap("Don’t share")
        p.wait("You kept some records private")
        check(not p.shows("Low mood"), "the answer names what was not shared")
        ask("What about my mood?")
        p.tap("Share for just this answer")
        p.wait("Uses sensitive records that you shared")
        p.shot("demo-17-chat-shared")

    def agents():
        p.settings()
        p.scroll_tap("AI agents")
        p.wait("Access ended")
        p.tap("Add an AI agent")
        allow("While using the app")
        p.scroll("Or type the code")
        p.fill(0, "7Q4K-2MXD-9TRA-HW3P")
        p.back()
        p.scroll_tap("Continue")
        p.wait("Let in an AI agent?")
        p.scroll_tap("Approve")
        p.wait("Give these six words to the agent")
        p.shot("demo-18-six-words")

    def appointments():
        return [r for r in p.events() if r["title"] == HIDDEN]

    def calendar_on():
        p.settings()
        p.shot("demo-19-settings")
        p.scroll_tap("Appointments in my calendar")
        allow("Allow")
        time.sleep(4)
        rows = p.events()
        check({r["title"] for r in rows} <= {HIDDEN, "Health reminder"} and appointments(), f"events: {rows}")
        check(all(r["eventLocation"] == "NULL" and r["description"] == "NULL" for r in rows), f"details without asking: {rows}")
        alerts = p.rows("reminders", ["event_id", "minutes"], f"event_id={appointments()[0]['_id']}")
        check(sorted(int(r["minutes"]) for r in alerts) == [60, 1440], f"alerts: {alerts}")
        p.leave_and_return()
        time.sleep(3)
        check(p.events() == rows, "another run changed the events")
        p.settings()
        p.scroll_tap("Show details")
        time.sleep(4)
        check(any("Dr Example" in r["title"] and "Bring the home readings" in r["description"] for r in p.events()), f"details: {p.events()}")
        p.tap("Show details")
        time.sleep(4)

    def calendar_moved():
        """The person moves the event, then deletes it, in another app."""
        row, later = appointments()[0], 24 * 60 * 60_000
        same = lambda: next(r for r in p.events() if r["_id"] == row["_id"])
        p.sh(f"content update --uri content://com.android.calendar/events/{row['_id']} --bind dtstart:l:{int(row['dtstart']) + later} --bind dtend:l:{int(row['dtend']) + later}")
        p.home()
        p.leave_and_return()
        time.sleep(4)
        p.scroll("You changed 1 event in your calendar")
        p.shot("demo-20-calendar-moved")
        p.tap_at([b for t, b, _ in p.nodes() if t == "To check"][0])
        p.wait("Now in your calendar")
        p.tap("Move it here too")
        p.wait("Nothing to decide.")
        check(int(same()["dtstart"]) == int(row["dtstart"]) + later, f"after moving: {same()}")

    def widget():
        p.empty_home()
        p.add_widget("Anamnesis Demo")
        p.on_home("Ask")
        p.shot("demo-21-widget")
        check(p.shows("Dr Example"), f"the next appointment is not on the widget: {p.texts()}")
        p.tap_at(p.on_home("Ask")[1])
        p.wait("Your question")
        p.tap_at(p.on_home("How do I feel?")[1])
        p.wait("Something else")
        p.tap_at(p.on_home("Scan")[1])
        p.wait("Choose a photo or file")

    def elsewhere():
        p.settings()
        p.scroll_tap("Add a passkey")
        p.wait("spare key")
        p.tap("Add a passkey")
        p.tap("OK")
        p.wait("Your new passkey is ready.", 60)
        p.tap("Done")
        p.scroll_tap("Sign out everywhere else")
        p.wait("Only this phone stays signed in")
        p.shot("demo-22-elsewhere")
        p.tap_lowest("Sign out everywhere else")
        time.sleep(2)
        if p.shows("OK"):  # Not when the passkey was used a moment ago.
            p.tap("OK")
        p.wait("Only this phone can open your records now")
        p.tap("Done")
        p.scroll_tap("AI agents")
        p.wait("No AI agent can read your records.")

    def deleted():
        p.settings()
        p.scroll_tap("Delete account")
        p.wait("erased in 7 days")
        p.tap("Delete my account")
        p.tap("OK")
        p.wait("It will be erased on")
        p.shot("demo-23-deleting")
        p.tap("Keep my account")
        time.sleep(2)
        if p.shows("Your phone asks here"):
            p.tap("OK")
        p.wait("Ask a question")

    def signed_out():
        p.settings()
        p.scroll_tap("Sign out")
        p.wait("calendar on this phone are removed too")
        p.tap_lowest("Sign out")
        p.wait("Create an account")
        time.sleep(3)
        check(not p.calendars(), "the calendar is still there")
        p.on_home("Ask")
        check(not p.shows("Dr Example"), f"the widget still shows {p.texts()}")

    def another_phone():
        """A passkey from another phone: this phone is offered its own."""
        p.start()
        p.tap("Sign in")
        p.tap("USE ANOTHER PHONE")
        p.wait("Add a passkey to this phone")
        p.shot("demo-24-passkey-here")
        p.tap("Add a passkey to this phone")
        p.tap("OK")
        p.wait("Ask a question", 60)

    s.run("largest text: from the first opening to a saved document", first_scan_large)
    s.run("largest text: ask a question", question_large)
    s.run("largest text: note a headache, twice", feel_large)
    s.run("sign up, after closing the passkey sheet once, and scan", change_dose_empty)
    if s.failed and s.failed[-1].startswith("sign up"):
        normal()
        return s.failed
    s.run("largest text: a reminder for the scanned medicine", reminders)
    s.run("a reminder edited by the person, then a new dose", edited_then_changed)
    s.run("another time zone while the app is closed", time_zone)
    s.run("the calendar app rings", alert)
    s.run("largest text: stop the medicine, and its reminder goes", stop_large)
    normal()
    s.run("records, and adding", tabs)
    s.run("largest text: a record added by hand, and undo", by_hand)
    s.run("largest text: the keyboard covers no field", keyboard)
    s.run("a symptom's page and its reminder", symptom_page)
    s.run("a suggestion of an agent", to_check)
    s.run("chat: asking before sensitive records", chat)
    s.run("approve an agent", agents)
    s.run("appointments in the calendar", calendar_on)
    s.run("an appointment moved in the calendar app", calendar_moved)
    s.run("the widget", widget)
    s.run("add a passkey, then sign out everywhere else", elsewhere)
    s.run("delete the account and keep it", deleted)
    s.run("signing out clears the calendar and the widget", signed_out)
    s.run("sign in with another phone, then a passkey here", another_phone)
    for walk, taps in counts.items():
        print(f"taps    {taps:2}  {walk}")
    return s.failed


def real(p, program):
    s, host = Steps(p, "real"), Host(program)
    online = lambda: p.adb("reverse", f"tcp:{host.port}", f"tcp:{host.port}")
    offline = lambda: p.adb("reverse", "--remove", f"tcp:{host.port}")
    secure = "/data/data/app.anamnesis/no_backup/secure"
    passkeys = "no_backup/anamnesis-software-passkey-for-debug-builds-only"

    def kind(name):
        """When the software passkey of the debug app gives the output that protects the records."""
        p.sh(f"setprop debug.anamnesis.passkey {name}")

    def joined():
        """The other phone gets the app's passkeys, as a Google account would bring them there."""
        with tempfile.NamedTemporaryFile() as f:
            f.write(p.adb("exec-out", f"run-as app.anamnesis cat {passkeys}"))
            f.flush()
            host.do(f"join {f.name}")

    def sync():
        p.settings()
        p.scroll_tap("Send and receive")
        p.scroll_tap("Update now")
        time.sleep(4)

    def allow():
        time.sleep(1.5)
        for name in ["While using the app", "Allow"]:
            if p.shows(name):
                return p.tap(name)

    def start_sign_up():
        p.fresh()
        p.tap("More options")
        p.tap("Server: ")
        p.fill(0, host.url)
        p.tap("Use this server")
        p.scroll_tap("Create an account")
        p.wait("only key to your records")
        p.scroll_tap("Continue")
        p.wait("Make a test passkey?")

    def unsuitable():
        kind("none")
        start_sign_up()
        p.tap("OK")
        p.wait("One more time")
        p.scroll_tap("Continue")
        p.wait("Use the test passkey?")
        p.tap("OK")
        p.wait("cannot protect your records", 60)
        p.shot("real-01-unsuitable")

    def sign_up_twice():
        """A passkey that protects the records only when it is used. The second sheet is closed once."""
        kind("signin")
        start_sign_up()
        p.tap("OK")
        p.wait("One more time")
        p.shot("real-02-one-more-time")
        p.scroll_tap("Continue")
        p.wait("Use the test passkey?")
        p.tap("CANCEL")
        p.wait("One more time")
        p.scroll_tap("Continue")
        p.tap("OK")
        p.wait("Scan your first document", 60)

    def sign_up():
        kind("creation")
        start_sign_up()
        p.tap("OK")
        p.wait("Scan your first document", 60)
        p.shot("real-03-account")
        p.scroll_tap("Later")
        p.wait("Ask a question")

    def other_phone():
        joined()
        sync()
        medicine()
        p.shot("real-04-from-other-phone")

    def medicine():
        p.home()
        p.tap("Records")
        p.tap("Medicines")
        p.scroll_tap("Testafen")
        p.wait("Taking now")

    def symptoms_both_ways():
        host.do(f"feel Dizziness {datetime.date.today()} 6")
        sync()
        p.home()
        p.scroll("6 of 10, moderate, today")
        p.home()
        p.tap("How do I feel?")
        p.scroll_tap("Headache")
        p.scroll_tap("3, Mild")
        p.wait("Saved")
        p.scroll_tap("Done")
        p.home()
        p.shot("real-04-symptoms")
        sync()
        facts = host.facts()
        check(any('"severity":3' in f for f in facts) and any('"text":"Headache"' in f for f in facts), f"the other phone lacks the note: {facts}")

    def type_in(kind, name):
        p.home()
        p.scroll_tap("Add a record")
        p.scroll_tap(kind)
        time.sleep(1)
        p.fill(0, name)
        p.tap("Save")
        p.wait("Now in your records")

    def typed_records():
        for kind, name in [("Medicine", "Typedol"), ("Allergy or reaction", "Peanut"), ("Condition", "Hay fever")]:
            type_in(kind, name)
        p.shot("real-05-typed")
        sync()
        for name in ["Typedol", "Peanut", "Hay fever"]:
            check(is_fact(name), f"the other phone lacks {name}: {host.facts()}")

    def titles():
        return sorted(r["title"] for r in p.events())

    def remind():
        medicine()
        p.scroll_tap("Add to reminders")
        p.wait("Testafen, 200 mg, 8:00")
        p.press("Add to reminders")
        allow()
        p.wait("Taking now")
        time.sleep(3)
        check(titles() == ["Testafen, 200 mg"] * 2, f"events: {p.events()}")

    def daily_sync(command, days):
        """The app is not open. The daily job brings the change of the other phone to the reminders. A job never runs early, so the clock goes ahead."""
        p.sh("input keyevent 3; sleep 3; am kill app.anamnesis")
        host.do(command)
        try:
            p.clock(datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(days=days, hours=1))
            jobs = re.findall(r"JOB androidx\.work\.systemjobscheduler:u0a\d+/(\d+): \S+ \S+@app\.anamnesis/", p.sh("dumpsys jobscheduler app.anamnesis"))
            check(jobs, "no job is planned")
            for job in jobs:
                p.sh(f"cmd jobscheduler run -f -n androidx.work.systemjobscheduler app.anamnesis {job}")
            time.sleep(15)
        finally:
            p.clock()

    def changed_elsewhere():
        today = datetime.date.today()
        daily_sync(f"dose {today} 300", 1)
        check(titles() == ["Testafen, 300 mg"] * 2, f"an old dose is still there: {titles()}")
        p.start()
        p.wait("Reminders were changed: Testafen")
        p.shot("real-05-reminder-changed")

    def stopped_elsewhere():
        daily_sync(f"stop {datetime.date.today()}", 2)
        check(not titles(), f"reminders of a stopped medicine: {titles()}")
        p.start()
        p.wait("Reminders were removed: Testafen")

    def agent():
        code = next(l for l in host.do("agent") if l.startswith("code: "))[6:]
        p.settings()
        p.scroll_tap("AI agents")
        p.tap("Add an AI agent")
        allow()
        p.scroll("Or type the code")
        p.fill(0, code)
        p.back()
        p.scroll_tap("Continue")
        p.wait("Let in an AI agent?", 60)
        p.scroll_tap("It may suggest changes")
        p.scroll_tap("Approve")
        p.wait("Give these six words to the agent", 60)
        p.shot("real-06-six-words")
        words = next(t for t in p.texts() if re.fullmatch(r"[a-z]+( [a-z]+){5}", t))
        host.do(f"words {words}")

    def is_fact(name):
        return any(f'"text":"{name}"' in f for f in host.facts())

    def suggestion(name):
        host.do(f"propose {name}")
        sync()
        p.home()
        p.tap("waiting for you")
        p.scroll_tap("Suggested by Test agent")
        p.wait(name)

    def accept():
        suggestion("Test rash")
        p.scroll_tap("Save")
        p.wait("Now in your records")
        sync()
        check(is_fact("Test rash"), "the other phone does not have the accepted record")

    def replaced_on_screen():
        suggestion("Test cough")
        host.do("change")
        p.leave_and_return()
        p.wait("Test cough (changed)")
        p.shot("real-07-suggestion-changed")
        check(not is_fact("Test cough") and not is_fact("Test cough (changed)"), "something was confirmed")

    def store_fails():
        p.stop()
        p.sh(f"run-as app.anamnesis sh -c 'chmod 000 {secure}/*'")
        p.start()
        p.wait("Your records cannot be opened right now")
        check(not p.shows("Erase"), "erasing is offered after a temporary failure")
        p.sh(f"run-as app.anamnesis sh -c 'chmod 600 {secure}/*'")
        p.tap("Try again")
        p.wait("Ask a question")

    def chat():
        """There is no key for the AI service, so the way ends at its error. The question must not get lost."""
        p.home()
        p.tap("Ask a question")
        p.scroll_tap("Turn on the chat")
        p.fill(0, "What allergies do I have?")
        p.tap("Send")
        p.wait("Try again", 90)
        p.shot("real-08-chat-no-service")
        shown = " ".join(p.texts())
        check("What allergies do I have?" in shown, "the question is gone")
        check(any(t in shown for t in ["The AI did not answer", "No answer came back", "could not be verified"]), f"unclear: {shown}")

    def scan():
        """A page chosen from the phone. The AI service cannot read it, the page is kept, and it can be saved without reading."""
        p.adb("push", str(SCREENS / "demo-01-intro-2-large.png"), "/sdcard/Download/testpage.png")
        p.sh("am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d file:///sdcard/Download/testpage.png")
        p.home()
        p.tap("Scan a document")
        allow()
        p.scroll_tap("Choose a photo or file")
        time.sleep(4)
        if not p.shows("testpage"):
            p.tap("Show roots")
            time.sleep(1)
            p.tap_lowest("Downloads")
            time.sleep(2)
        p.shot("real-08-choose")
        p.tap("testpage.png")
        time.sleep(4)
        p.shot("real-08-page")
        p.scroll_tap("Yes, read it")
        p.wait("Your paper was not read", 90)
        p.shot("real-08-scan-no-service")
        shown = " ".join(p.texts())
        check("The page is still here" in shown, f"unclear: {shown}")
        print("scan:", shown[:500])
        p.scroll_tap("Only keep it, do not read it")
        time.sleep(4)
        p.wait("Page 1 of 1")
        sync()

    def unsent():
        """A record is added offline while the other phone signs out everywhere else. It must arrive after signing in again."""
        offline()
        type_in("Condition", "Offline itch")
        host.do("elsewhere")
        online()
        p.restart()
        p.leave_and_return()
        p.wait("Sign in again", 60)
        p.shot("real-09-access-ended")
        p.tap_lowest("Sign in again")
        p.wait("Use the test passkey?", 30)
        p.tap("OK")
        time.sleep(8)
        sync()
        check(is_fact("Offline itch"), "the change made offline did not move over")

    def add_passkey():
        p.settings()
        p.scroll_tap("Add a passkey")
        p.wait("spare key")
        p.tap("Add a passkey")
        for _ in range(3):
            time.sleep(3)
            if p.shows("test passkey?"):
                p.tap("OK")
        p.wait("Your new passkey is ready.", 60)
        p.tap("Done")

    def elsewhere_only():
        p.settings()
        p.scroll_tap("Sign out everywhere else")
        p.wait("Only this phone stays signed in")
        p.tap_lowest("Sign out everywhere else")
        for _ in range(60):
            time.sleep(1)
            if p.shows("Use the test passkey?"):
                p.tap("OK")
            if p.shows("Only this phone can open your records now"):
                break
        p.wait("Only this phone can open your records now")
        p.tap("Done")

    def elsewhere():
        host.do("unsent Unsent rash")
        elsewhere_only()
        check("AccessEnded" in host.do("state")[-2], "the other phone still has access")
        joined()
        check(is_fact("Unsent rash"), "what the other phone had not sent is lost")
        sync()
        p.home()
        p.tap("Records")
        p.scroll_tap("Condition")
        p.scroll("Unsent rash")

    def go_back():
        """The person sees what would be lost, and goes back. The other phone can go on at once."""
        host.do("file")
        sync()
        p.settings()
        p.scroll_tap("Sign out everywhere else")
        p.wait("Only this phone stays signed in")
        p.tap_lowest("Sign out everywhere else")
        for _ in range(20):
            time.sleep(1)
            if p.shows("Use the test passkey?"):
                p.tap("OK")
            if p.shows("Something would be lost"):
                break
        p.wait("Something would be lost")
        p.shot("real-09-lost")
        try:
            held = host.do("write While it waits")
        except Failed as e:
            held = [str(e)]
        check("waiting 0" not in held, f"the other phone could still send: {held}")
        p.scroll_tap("Stop")
        time.sleep(3)
        check("waiting 0" in host.do("write After going back"), "the other phone cannot go on")
        host.do("file-back")
        sync()
        p.home()
        p.tap("Records")
        p.scroll_tap("Condition")
        p.scroll("While it waits")

    def restored():
        """The server goes back to a backup from before the sign-out. The other phone, or a thief with it, writes something."""
        host.do("backup")
        elsewhere_only()
        host.do("restore")
        host.do("write Late cough")
        p.leave_and_return()
        for _ in range(3):
            if p.shows("Sign in again"):
                break
            sync()
            p.home()
        p.shot("real-12-log-changed")
        p.tap_lowest("Sign in again")
        time.sleep(1)
        if not p.shows("Use the test passkey?"):
            p.tap_lowest("Sign in again")
        p.wait("Use the test passkey?", 30)
        p.tap("OK")
        p.wait("The server went back to an older copy", 60)
        p.shot("real-12-restored")
        p.scroll_tap("Sign out everywhere else")
        p.wait("Only this phone can open your records now", 120)
        p.tap("Done")
        p.wait("Added while the server was out of date", 30)
        p.shot("real-12-late")
        check(not p.shows("Late cough (") and not is_seen("Late cough"), "a late entry counts by itself")
        p.home()
        p.tap("Look")
        p.scroll_tap("Late cough")
        p.wait("You have no such record")
        p.scroll_tap("Keep this entry")
        time.sleep(3)
        p.home()
        check(is_seen("Late cough"), "the kept entry is not among the records")
        joined()
        sync()
        check(is_fact("Late cough"), "the other phone lacks the kept entry")

    def is_seen(name):
        """Among the conditions of the app."""
        p.home()
        p.tap("Records")
        p.scroll_tap("Condition")
        time.sleep(1)
        try:
            p.scroll(name)
            return True
        except Failed:
            return False

    def deletion():
        host.do("delete")
        p.leave_and_return()
        p.wait("It will be erased on", 60)
        p.shot("real-10-closing")
        p.scroll_tap("Keep my account")
        time.sleep(3)
        if p.shows("Use the test passkey?"):
            p.tap("OK")
        p.wait("Ask a question", 60)
        check("Open" in host.do("state")[-2], "the account is not open again")

    def sign_out_and_in():
        p.settings()
        p.scroll_tap("Sign out")
        # The calendar is named when there is one, which depends on the steps before.
        p.wait("calendar on this phone are removed too" if titles() else "Your passkey brings them back")
        p.tap_lowest("Sign out")
        p.wait("Create an account", 60)
        time.sleep(3)
        check(not p.calendars(), "the calendar is still there")
        check(not p.sh(f"run-as app.anamnesis ls no_backup/vault 2>/dev/null"), "records are still on the phone")
        p.tap("Sign in")
        p.wait("Use the test passkey?", 30)
        p.tap("OK")
        p.wait("Ask a question", 60)
        sync()
        p.home()
        p.tap("Records")
        p.scroll_tap("Condition")
        p.scroll("Test hay fever")

    def key_lost():
        p.stop()
        p.sh(f"run-as app.anamnesis rm -r {secure}")
        p.start()
        p.wait("cannot be opened any more")
        p.shot("real-11-key-lost")
        p.scroll_tap("Remove my records")
        time.sleep(1)
        p.tap_lowest("Remove")
        p.wait("Create an account")

    try:
        online()
        s.run("a passkey that cannot protect the records", unsuitable)
        s.run("a passkey that works only at sign-in, closed once", sign_up_twice)
        s.run("sign up", sign_up)
        s.run("another phone with the same passkey", other_phone)
        s.run("symptoms in both directions", symptoms_both_ways)
        s.run("a medicine, an allergy and a condition typed in reach the other phone", typed_records)
        s.run("signed out by the other phone, with an unsent record", unsent)
        s.run("sign out everywhere else, with an unsent record on the other phone", elsewhere)
        s.run("going back lets the other phone go on", go_back)
        s.run("a restored server, and what came in meanwhile", restored)
        s.run("the other phone deletes the account; keep it here", deletion)
        s.run("reminders for a medicine", remind)
        s.run("the dose changes on the other phone, this app is closed", changed_elsewhere)
        s.run("the medicine stops on the other phone, this app is closed", stopped_elsewhere)
        s.run("scan without an AI service: a clear error", scan)
        s.run("chat without an AI service: a clear error", chat)
        s.run("let in an agent", agent)
        s.run("accept a suggestion", accept)
        s.run("a suggestion replaced while on screen", replaced_on_screen)
        s.run("secure store fails for a while", store_fails)
        s.run("add a passkey", add_passkey)
        s.run("sign out, then sign in", sign_out_and_in)
        s.run("the key is lost", key_lost)
    finally:
        kind('""')
        offline()
        host.close()
    return s.failed


if __name__ == "__main__":
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("what", choices=["demo", "real"])
    a.add_argument("--host", help="the built program of this folder")
    a.add_argument("--only", action="append", default=[], help="run only the steps with this in their name; can be repeated")
    a.add_argument("--serial", default="emulator-5554")
    o = a.parse_args()
    Steps.only = o.only
    if o.what == "real" and not o.host:
        a.error("real needs --host")
    SCREENS.mkdir(exist_ok=True)
    phone = Phone(o.serial, "app.anamnesis" if o.what == "real" else "app.anamnesis.demo")
    phone.clock()
    try:
        failed = real(phone, o.host) if o.what == "real" else demo(phone)
    finally:
        phone.clock()
    print(f"{len(failed)} failed")
    sys.exit(len(failed))
