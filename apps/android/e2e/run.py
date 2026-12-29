#!/usr/bin/env python3
"""Drives the real debug app on a running emulator against a real server on this computer.

    cargo gc build -p hl-sim -p pain-diary --bin hl-testserver --bin pain-diary
    apps/android/gradlew -p apps/android assembleRealDebug
    apps/android/e2e/run.py [--serial emulator-5554]

It erases the data of the app, restarts the emulator and sets its clock. Use an emulator made for tests, with root (an
image without Google Play). The passkey is made in software. Not covered: the phone's own passkeys and the screen lock.
"""
import argparse, os, re, subprocess, sys, tempfile, time
import xml.etree.ElementTree as ET
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
APP = "app.anamnesis"


class Failed(Exception):
    pass


def check(ok, what):
    if not ok:
        raise Failed(what)


class Phone:
    def __init__(self, serial):
        sdk = os.environ.get("ANDROID_HOME", os.path.expanduser("~/Library/Android/sdk"))
        self.command = [f"{sdk}/platform-tools/adb", "-s", serial]

    def adb(self, *args, seconds=120):
        return subprocess.run([*self.command, *args], capture_output=True, timeout=seconds, text=True, errors="replace").stdout

    def sh(self, command):
        return self.adb("shell", command).strip()

    def nodes(self):
        for _ in range(8):
            self.sh("rm -f /data/local/tmp/ui.xml; uiautomator dump /data/local/tmp/ui.xml")
            text = self.adb("exec-out", "cat /data/local/tmp/ui.xml")
            try:
                root = ET.fromstring(text)
            except ET.ParseError:
                time.sleep(1)
                continue
            found = [(n.get("text") or n.get("content-desc") or "", [int(x) for x in re.findall(r"\d+", n.get("bounds"))], n.get("class")) for n in root.iter("node")]
            wait = next((b for t, b, _ in found if t == "Wait"), None)  # "isn't responding": a slow emulator
            if wait is None:
                return found
            self.tap_at(wait)
        return []

    def find(self, text):
        found = [(t, b) for t, b, _ in self.nodes() if b[3] > b[1]]
        return next((b for t, b in found if t == text), None) or next((b for t, b in found if text in t), None)

    def sees(self, text, seconds=20):
        end = time.time() + seconds
        while True:
            box = self.find(text)
            if box:
                return box
            if time.time() > end:
                raise Failed(f"“{text}” is not shown, but: " + " | ".join(t for t, _, _ in self.nodes() if t)[:600])
            self.sh("input swipe 500 1300 500 800 300")

    def tap_at(self, b):
        self.sh(f"input tap {(b[0] + b[2]) // 2} {(b[1] + b[3]) // 2}")
        time.sleep(1.5)

    def tap(self, *texts):
        for text in texts:
            self.tap_at(self.sees(text))

    def type(self, field, text):
        self.tap(field)
        self.sh("input text " + text.replace(" ", "%s"))
        time.sleep(1)

    def hide_keyboard(self):
        if "mInputShown=true" in self.sh("dumpsys input_method"):
            self.sh("input keyevent 111")
            time.sleep(1)

    def start(self):
        self.sh(f"am start -W -n {APP}/.MainActivity")

    def booted(self):
        self.adb("wait-for-device", seconds=300)
        for _ in range(150):
            if self.sh("getprop sys.boot_completed") == "1":
                return
            time.sleep(2)
        raise Failed("the emulator does not start")

    def alarms(self):
        """(milliseconds, window) of every reminder that Android holds."""
        out = self.sh("dumpsys alarm")
        found = re.findall(r"RTC_WAKEUP #\d+: Alarm\{\S+ type 0 origWhen (\d+) whenElapsed \d+ " + re.escape(APP) + r"\}(.*?)(?=\n\s+(?:RTC|ELAPSED)|\Z)", out, re.S)
        return [(int(at), "window=0 " in rest or "window=0\n" in rest) for at, rest in found if "ReminderReceiver" in rest]

    def notes(self):
        out = self.sh("dumpsys notification --noredact")
        return re.findall(rf"pkg={re.escape(APP)} .*?android\.title=String \((.*?)\)", out, re.S)


def run(phone, server):
    def step(name):
        print(f"… {name}", flush=True)

    step("start with a passkey")
    phone.adb("root")
    phone.booted()
    phone.adb("install", "-r", "-t", str(HERE.parent / "app/build/outputs/apk/real/debug/app-real-debug.apk"))
    phone.sh(f"pm clear {APP}")
    phone.sh(f"appops set {APP} SCHEDULE_EXACT_ALARM default")
    phone.sh(f"pm grant {APP} android.permission.POST_NOTIFICATIONS")
    phone.adb("reverse", f"tcp:{server.port}", f"tcp:{server.port}")
    phone.sh(f"setprop debug.anamnesis.server {server.url}")
    phone.sh("setprop debug.anamnesis.passkey creation")
    phone.start()
    phone.tap("Start a new record", "Create a passkey", "OK", "Add a person")
    phone.type("Name", "Eve Example")
    phone.hide_keyboard()
    phone.tap("Add")
    phone.sees("Eve Example")

    step("log a symptom")
    phone.tap("Log")
    phone.tap("Symptom")
    phone.sees("For Eve Example")
    phone.type("Name", "Cough")
    phone.hide_keyboard()
    phone.tap("Save for Eve Example")
    phone.sees("Saved")
    phone.tap("Done")

    step("a medicine and its plan")
    phone.tap("People", "Eve Example", "Medicines", "Add a medicine")
    phone.type("Name", "Losartan")
    phone.hide_keyboard()
    phone.tap("Save for Eve Example", "Medicine plan")
    phone.type("Amount", "50")
    phone.type("Unit", "mg")
    phone.hide_keyboard()
    phone.tap("How often", "Every day", "Save for Eve Example")
    phone.sees("Saved")
    phone.tap("Done")
    phone.sees("50 mg, daily at 08:00")

    step("another app is connected with its link, writes and reads")
    with tempfile.TemporaryDirectory() as folder:
        def diary(*args):
            done = subprocess.run([str(ROOT / "target/debug/pain-diary"), "--data-dir", folder, "--server", server.url, *args], capture_output=True, text=True)
            check(done.returncode == 0, f"the diary: {done.stdout}{done.stderr}")
            return done.stdout.strip()

        phone.sh(f"am start -W -a android.intent.action.VIEW -d '{diary('connect', '--link')}' {APP}")
        phone.sees("It calls itself “Pain diary”")
        phone.tap("Eve Example", "It may add entries", "Connect to Eve Example")
        time.sleep(5)
        diary("log", "6", "back")
        check("back" in diary("show"), "the diary does not see its own entry")
        check("Cough" not in diary("show"), "the diary sees what was written before")
    phone.tap("People", "Eve Example", "Sharing")
    phone.sees("Pain diary")
    phone.tap("Disconnect")
    time.sleep(5)

    step("reminders are planned, on the minute if allowed, and again after a restart")
    planned = phone.alarms()
    check(5 < len(planned) <= 64, f"{len(planned)} alarms")
    check(not any(exact for _, exact in planned), "exact alarms without the permission")
    phone.sh(f"appops set {APP} SCHEDULE_EXACT_ALARM allow")
    time.sleep(6)
    check(phone.alarms() and all(exact for _, exact in phone.alarms()), "the alarms did not become exact")
    phone.adb("reboot")
    time.sleep(15)
    phone.booted()
    for _ in range(30):
        if phone.alarms():
            break
        time.sleep(3)
    again = phone.alarms()
    check(sorted(at for at, _ in again) == sorted(at for at, _ in planned), f"{len(again)} alarms after the restart, {len(planned)} before")

    step("a reminder names the person and the time, not the medicine")
    phone.adb("root")
    phone.booted()
    was = time.time()
    first = min(at for at, _ in again) / 1000
    phone.sh("settings put global auto_time 0")
    phone.sh(f"date @{int(first) - 8}")
    for _ in range(20):
        time.sleep(2)
        if phone.notes():
            break
    notes = phone.notes()
    phone.sh(f"date @{int(time.time())}")
    check(any("Eve Example" in n for n in notes), f"notifications: {notes}")
    check(not any("Losartan" in n for n in notes), f"the medicine is named: {notes}")
    print(f"  {notes}")

    step("a push that the phone cannot place still says something")
    phone.sh(f"am broadcast -n {APP}/.PushReceiver --es timer {'0' * 32}")
    for _ in range(12):
        time.sleep(2)
        if "You have a reminder" in phone.notes():
            break
    check("You have a reminder" in phone.notes(), f"notifications: {phone.notes()}")

    step("clear the phone, and sign in with the passkey alone")
    phone.adb("reverse", f"tcp:{server.port}", f"tcp:{server.port}")
    phone.sh(f"setprop debug.anamnesis.server {server.url}")
    phone.sh("setprop debug.anamnesis.passkey creation")
    phone.sh(f"am force-stop {APP}")
    phone.start()
    phone.tap("Settings", "Account and server")
    phone.sees("Waiting to be sent")
    texts = [t for t, _, _ in phone.nodes() if t]
    check(texts[texts.index("Waiting to be sent") + 1] == "0", "something was not sent")
    phone.tap("Clear this phone")
    phone.sees("Clear the records on this phone?")
    phone.tap_at([b for t, b, _ in phone.nodes() if t == "Clear this phone"][-1])
    phone.sees("Start a new record")
    check(not phone.alarms(), "reminders of a record that is gone")
    phone.tap("Sign in with a passkey", "OK")
    phone.tap("People", "Eve Example")
    phone.sees("Cough")
    check(phone.alarms(), "no reminders after signing in")

    step("delete the record, then the account")
    phone.tap("Sharing", "Delete this record")
    phone.sees("Nobody can bring it back")
    phone.tap_at([b for t, b, _ in phone.nodes() if t == "Delete this record"][-1])
    time.sleep(4)
    phone.tap("People")
    check(not any("Eve Example" in t for t, _, _ in phone.nodes()), "the record is still there")
    phone.tap("Settings")
    phone.tap("Account and server", "Delete my account", "Delete everything")
    phone.sees("Start a new record")
    phone.tap("Sign in with a passkey", "OK")
    time.sleep(4)
    check(phone.find("OK"), "a deleted account can still be opened")
    phone.tap("OK")

    step("nothing about health in the log")
    # Only what the app writes itself: the tool that reads the screen for this test logs what it sees.
    uid = next(l.rsplit("uid:", 1)[1] for l in phone.sh("pm list packages -U").splitlines() if l.startswith(f"package:{APP} "))
    log = phone.adb("logcat", "-d", f"--uid={uid}")
    check(len(log) > 1000, "the log of the app cannot be read")
    for word in ("Losartan", "Eve Example", "Cough"):
        lines = [l for l in log.splitlines() if word in l]
        check(not lines, f"the log has {word}: {lines[:2]}")
    check("FATAL EXCEPTION" not in log, "the app crashed")


class LocalServer:
    def __enter__(self):
        self.process = subprocess.Popen([str(ROOT / "target/debug/hl-testserver")], stdout=subprocess.PIPE, text=True)
        self.url = self.process.stdout.readline().split()[1]
        self.port = self.url.rsplit(":", 1)[1]
        return self

    def __exit__(self, *_):
        self.process.terminate()


if __name__ == "__main__":
    options = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    options.add_argument("--serial", default="emulator-5554")
    phone = Phone(options.parse_args().serial)
    with LocalServer() as server:
        try:
            run(phone, server)
        except Failed as e:
            print(f"✘ {e}")
            sys.exit(1)
    print("✓ everything")
