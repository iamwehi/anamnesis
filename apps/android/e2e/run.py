#!/usr/bin/env python3
"""Drives the installed apps on a running emulator and checks what they do.

    cargo build --manifest-path e2e/Cargo.toml
    e2e/run.py demo                 # the demo's main flows
    e2e/run.py real --host PROGRAM  # the real app with a real server and a first device

It erases the data of the app it tests. Screenshots go to e2e/screens. The exit code is the number of failed steps.
Not covered: passkeys, which need a server with a domain that names this app.
"""
import argparse, os, re, subprocess, sys, time
import xml.etree.ElementTree as ET
from pathlib import Path

SCREENS = Path(__file__).resolve().parent / "screens"
SDK = os.environ.get("ANDROID_HOME", os.path.expanduser("~/Library/Android/sdk"))
CHANGED = "This suggestion changed. Please check it again."


class Failed(Exception):
    pass


def check(ok, what):
    if not ok:
        raise Failed(what)


class Phone:
    def __init__(self, serial, app):
        self.adb_command, self.app = [f"{SDK}/platform-tools/adb", "-s", serial], app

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
            found = [(n.get("text") or n.get("content-desc") or "", tuple(map(int, re.findall(r"\d+", n.get("bounds")))), n.get("class")) for n in root.iter("node")]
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
        self.sh(f"input tap {(b[0] + b[2]) // 2} {(b[1] + b[3]) // 2}")
        time.sleep(0.8)

    def tap(self, text):
        self.tap_at(self.wait(text)[1])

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

    def fill(self, index, text):
        self.tap_at([n for n in self.nodes() if n[2] == "android.widget.EditText"][index][1])
        self.sh("input keyevent KEYCODE_MOVE_END; input keyevent " + "67 " * 60)
        self.sh(f"input text {text.replace(' ', '%s')}")
        time.sleep(0.6)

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
        self.sh(f"pm clear {self.app}")
        self.sh("logcat -c")
        self.start()

    def check_alive(self):
        check(self.sh(f"pidof {self.app}"), "the app is not running")
        crash = [l for l in self.sh("logcat -d").splitlines() if ("Fatal signal" in l or "FATAL EXCEPTION" in l)]
        check(not crash, f"crash: {crash[:2]}")


class Host:
    """The first device, the agent and the server (src/main.rs)."""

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

    def run(self, name, action):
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

    def sign_up():
        p.fresh()
        p.wait("Create an account")
        p.shot("demo-01-welcome")
        p.scroll_tap("Create an account")
        p.scroll_tap("Create a passkey")
        p.wait("Write these words on paper")
        words = dict(m.groups() for t in p.texts() if (m := re.fullmatch(r"(\d+)\. (\w+)", t)))
        check(len(words) == 12, f"{len(words)} words")
        p.scroll_tap("I have written them down")
        p.wait("Type these words")
        asked = [t.split()[1] for t in p.texts() if re.fullmatch(r"Word \d+", t)]
        for i, number in enumerate(asked):
            p.fill(i, words[number])
        p.scroll_tap("Finish")
        p.wait("suggestions are waiting")
        p.shot("demo-02-today")

    def dose():
        p.tap("Mark Examplol as taken")
        p.wait("Taken")
        p.shot("demo-03-dose-taken")

    def linked():
        p.tap("Review")
        p.wait("3 linked suggestions")
        p.scroll_tap("Correct")
        p.wait("Use my corrections")
        # The strength of the first ingredient: brand, name, strength.
        p.fill(2, "500")
        p.back()  # closes the keyboard
        p.scroll_tap("Use my corrections")
        p.wait("Undo my corrections")
        p.shot("demo-04-corrected")
        for _ in range(12):
            boxes = [b for t, b, _ in p.nodes() if t == "I checked this one" and b[3] < 2200 and b[1] > 300]
            for b in boxes:
                if not checked(p, b):
                    p.tap_at(b)
            if n := p.find("Accept the 3 I checked"):
                break
            p.sh("input swipe 540 1500 540 1000 900")
            time.sleep(0.7)
        p.shot("demo-05-linked")
        p.scroll_tap("Accept the 3 I checked")
        p.wait("Desk assistant")
        check(not p.shows("linked suggestions"), "the linked suggestions are still waiting")

    def agent_note():
        p.scroll("Note from Desk assistant")
        p.shot("demo-06-agent-note")
        p.scroll_tap("Accept")
        p.wait("Nothing is waiting for you.")
        p.back()

    def tabs():
        for tab, text in [("Medicines", "Placebex"), ("Symptoms", "Dizziness"), ("Care", "Dr Example"), ("Health", "Samplicillin")]:
            p.tap(tab)
            p.scroll(text)
            p.shot(f"demo-07-{tab.lower()}")

    s.run("sign up and type the words back", sign_up)
    s.run("log a dose", dose)
    s.run("correct and accept linked suggestions", linked)
    s.run("an agent's note carries its name", agent_note)
    s.run("open every tab", tabs)

    def agents():
        p.tap("Today")
        p.tap("More options")
        p.tap("Settings")
        p.scroll_tap("Devices and agents")
        p.wait("Access ended")
        p.shot("demo-08-agents")
        p.tap("Add a device or agent")
        time.sleep(2)
        if p.shows("While using the app"):
            p.tap("While using the app")
        p.scroll("Or type the code")
        p.fill(0, "7Q4K-2MXD-9TRA-HW3P")
        p.back()
        p.scroll_tap("Continue")
        p.wait("Let in an AI agent?")
        p.scroll_tap("Approve")
        p.wait("Give these six words to the agent")
        p.shot("demo-09-six-words")

    s.run("approve an agent", agents)
    return s.failed


def checked(p, box):
    """Whether the tick box in this row is on, read from the tree."""
    p.sh("uiautomator dump /data/local/tmp/ui.xml")
    root = ET.fromstring(p.adb("exec-out", "cat /data/local/tmp/ui.xml"))
    y = (box[1] + box[3]) // 2
    for n in root.iter("node"):
        b = tuple(map(int, re.findall(r"\d+", n.get("bounds"))))
        if n.get("checkable") == "true" and b[1] <= y <= b[3]:
            return n.get("checked") == "true"
    return False


def real(p, program):
    s, host = Steps(p, "real"), Host(program)
    online = lambda: p.adb("reverse", f"tcp:{host.port}", f"tcp:{host.port}")
    offline = lambda: p.adb("reverse", "--remove", f"tcp:{host.port}")
    secure = "/data/data/app.anamnesis/no_backup/secure"

    def today():
        p.restart()
        p.wait("Doses")

    def sync(expect="Last synced"):
        today()
        p.tap("More options")
        p.tap("Settings")
        p.scroll_tap("Sync")
        p.scroll_tap("Sync now")
        time.sleep(3)
        p.wait(expect)

    def show_code():
        p.fresh()
        p.scroll_tap("Server: ")
        p.fill(0, host.url)
        p.tap("Use this server")
        p.wait(f"Server: {host.url}")
        p.scroll_tap("Connect with my other device")
        p.wait("Waiting for your other device")
        p.shot("real-01-code")

    def code():
        return next(m.group() for t in p.texts() if (m := re.search(r"\b[0-9A-Z]{4}(-[0-9A-Z]{4})+\b", t)))

    def killed_while_waiting():
        before = code()
        p.restart()
        p.wait("Waiting for your other device")
        check(code() == before, "another code is shown after a restart")

    def join():
        words = next(l for l in host.do(f"approve {code()}") if l.startswith("words: "))[7:]
        p.wait("They match", 60)
        check(words in p.texts(), f"the six words differ from {words!r}: {p.texts()}")
        p.shot("real-02-six-words")
        p.tap("They match")
        p.wait("Mark Testafen as taken", 60)
        p.shot("real-03-today")
        p.tap("Health")
        p.scroll("Test hay fever")
        p.shot("real-04-health")

    def dose():
        today()
        p.tap("Mark Testafen as taken")
        p.wait("Taken")
        p.shot("real-05-dose")
        sync()
        p.shot("real-06-synced")
        intakes = [f for f in host.facts() if '"type":"intake"' in f]
        check(len(intakes) == 1 and '"status":"taken"' in intakes[0], f"the first device has {intakes}")

    def is_fact(name):
        return any(f'"text":"{name}"' in f for f in host.facts())

    def suggestion(name):
        host.do(f"propose {name}")
        today()
        p.wait("waiting for you to check")
        p.tap("Review")
        p.wait(name)

    def accept():
        suggestion("Test rash")
        p.shot("real-07-suggestion")
        check(p.shows("Test agent"), "the agent is not named")
        p.tap("Accept")
        p.wait("Nothing is waiting for you.")
        sync()
        check(is_fact("Test rash"), "the first device does not have the accepted record")

    def replaced_on_screen():
        suggestion("Test cough")
        host.do("change")
        p.leave_and_return()
        p.wait(CHANGED)
        p.wait("Test cough (changed)")
        p.shot("real-08-changed")
        sync()
        check(not is_fact("Test cough") and not is_fact("Test cough (changed)"), "something was confirmed")
        today()
        p.tap("Review")
        p.wait("Test cough (changed)")
        p.tap("Reject")
        p.wait("Nothing is waiting for you.")
        sync()

    def replaced_unseen():
        """The phone is offline, so only the server knows that the suggestion on the screen is old."""
        suggestion("Test cramp")
        offline()
        host.do("change")
        p.tap("Accept")
        time.sleep(2)
        p.shot("real-09-old-accepted-offline")
        online()
        sync()
        p.shot("real-10-old-accepted-synced")
        check(not is_fact("Test cramp (changed)"), "a version nobody saw was confirmed")
        print("        after an offline acceptance of the old version, the first device has:")
        for line in host.do("show"):
            if "Test cramp" in line:
                print("        ", line[:110])
        today()
        print("         the app shows:", " | ".join(p.texts())[:300])

    def offline_edit():
        offline()
        today()
        p.scroll_tap("Mark Testafen as taken")
        time.sleep(1.5)
        today()
        check(not p.shows("Mark Testafen as taken"), "the dose logged offline is gone after a restart")
        p.shot("real-11-offline")
        check(sum('"type":"intake"' in f for f in host.facts()) == 1, "it was sent while offline")
        online()
        sync()
        check(sum('"type":"intake"' in f for f in host.facts()) == 2, "the first device does not have the dose logged offline")

    def passkeys():
        """Lists and removes the first device's passkey. Making one needs a server with a domain."""
        today()
        p.tap("More options")
        p.tap("Settings")
        p.scroll_tap("Passkeys")
        p.wait("Remove")
        p.shot("real-12-passkeys")
        p.tap("Remove")
        p.wait("This is your last passkey.")
        p.tap_at([b for t, b, _ in p.nodes() if t == "Remove"][-1])
        p.wait("This account has no passkey.")
        sync()

    def store_fails():
        p.stop()
        p.sh(f"run-as app.anamnesis sh -c 'chmod 000 {secure}/*'")
        p.start()
        p.wait("Your records cannot be opened right now")
        p.shot("real-13-store-unavailable")
        check(not p.shows("Erase"), "erasing is offered after a temporary failure")
        p.sh(f"run-as app.anamnesis sh -c 'chmod 600 {secure}/*'")
        p.tap("Try again")
        p.wait("Doses")

    def key_lost():
        p.stop()
        p.sh(f"run-as app.anamnesis rm -r {secure}")
        p.start()
        p.wait("they can never be opened here again")
        p.shot("real-14-key-lost")
        p.scroll_tap("Erase this device")
        time.sleep(1)
        p.tap_at([b for t, b, _ in p.nodes() if t.startswith("Erase")][-1])
        p.wait("Create an account")

    try:
        online()
        s.run("show a code", show_code)
        s.run("force-stop while waiting keeps the code", killed_while_waiting)
        s.run("join and compare six words, then sync", join)
        s.run("log a dose", dose)
        s.run("accept a suggestion", accept)
        s.run("a suggestion replaced while on screen", replaced_on_screen)
        s.run("offline edit, force-stop, then sync", offline_edit)
        s.run("an old suggestion accepted offline", replaced_unseen)
        s.run("list and remove a passkey", passkeys)
        s.run("secure store fails for a while", store_fails)
        s.run("the key is lost", key_lost)
    finally:
        offline()
        host.close()
    return s.failed


if __name__ == "__main__":
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("what", choices=["demo", "real"])
    a.add_argument("--host", help="the built program of this folder")
    a.add_argument("--serial", default="emulator-5554")
    o = a.parse_args()
    if o.what == "real" and not o.host:
        a.error("real needs --host")
    SCREENS.mkdir(exist_ok=True)
    phone = Phone(o.serial, "app.anamnesis" if o.what == "real" else "app.anamnesis.demo")
    failed = real(phone, o.host) if o.what == "real" else demo(phone)
    print(f"{len(failed)} failed")
    sys.exit(len(failed))
