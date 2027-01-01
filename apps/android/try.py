#!/usr/bin/env python3
"""Uses the app on two phones as people with TalkBack would: it finds everything by what it says. Takes pictures.

    try.py FIRST SECOND PICTURES [part ...]     FIRST and SECOND as in `adb devices`

Needs a debug build on both, and a screen lock with the PIN 1234. It deletes the app's data first.
"""
import json, os, re, socket, subprocess, sys, threading, time

APP = "us.hauken.bound.debug"
ADB = os.path.join(os.environ.get("ANDROID_HOME", ""), "platform-tools/adb")
START = time.time()


class Phone:
    def __init__(self, serial, name, port, pictures):
        self.serial, self.name, self.port, self.pictures = serial, name, port, pictures
        self.problems = []

    def adb(self, *what, **more):
        done = subprocess.run([ADB, "-s", self.serial, *what], stdin=subprocess.DEVNULL, capture_output=True, timeout=60, **more)
        return done.stdout

    def shell(self, what):
        return self.adb("shell", what).decode(errors="replace").strip()

    def start(self, clear=True):
        """Starts the app with what listens to this script."""
        if clear:
            self.shell(f"pm clear {APP}")
            # How often it asks is Android's matter. That it's asked is tried once, in `permission`.
            self.shell(f"pm grant {APP} android.permission.ACCESS_LOCAL_NETWORK")
        self.shell("logcat -c")
        self.driver = subprocess.Popen([ADB, "-s", self.serial, "shell", "am", "instrument", "-w", f"{APP}/us.hauken.bound.Drive"],
                                       stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.adb("forward", f"tcp:{self.port}", "localabstract:bound-try")
        self.link = None
        # Android ends the app before it starts this, so the window comes after it.
        self.ask(do="see")
        self.open()

    def open(self):
        self.shell(f"am start -W -n {APP}/us.hauken.bound.Window")

    def ask(self, **what):
        end = time.time() + 20
        while True:
            try:
                if not self.link:
                    self.link = socket.create_connection(("127.0.0.1", self.port), 15).makefile("rw")
                self.link.write(json.dumps(what) + "\n")
                self.link.flush()
                line = self.link.readline()
                if line:
                    return json.loads(line)
            except OSError:
                pass
            self.link = None
            if time.time() > end:
                raise ConnectionError(f"{self.name}: no answer to {what}\n{self.log()[-3000:]}")
            time.sleep(0.2)

    def see(self):
        self.all = self.ask(do="see")["all"]
        return self.all

    def words(self):
        return [words(one) for one in self.see() if words(one)]

    def find(self, what, nth=0, wait=10, kind=None):
        """What says exactly this, or else what starts with it."""
        end = time.time() + wait
        while True:
            self.see()
            places = [place for place, one in enumerate(self.all) if not kind or one["kind"] == kind]
            hits = [place for place in places if what in (self.all[place]["says"], self.all[place]["hint"])]
            hits = hits or [place for place in places if words(self.all[place]).startswith(what)]
            # A button and its text may say the same. What can be pressed counts then.
            pressed = [place for place in hits if self.all[place].get("click")]
            hits = pressed or hits
            if len(hits) > nth:
                return hits[nth]
            if time.time() > end:
                raise Wrong(self, f"nothing says {what!r}")
            time.sleep(0.1)

    def tap(self, what, nth=0, wait=10):
        end = time.time() + wait
        while True:
            place = self.find(what, nth, wait)
            while place >= 0 and not self.all[place].get("click"):
                place = self.all[place]["parent"]
            if place >= 0 and self.all[place].get("on") and self.ask(do="click", at=place)["done"]:
                return
            if time.time() > end:
                raise Wrong(self, f"{what!r} can't be pressed")
            time.sleep(0.1)

    def fill(self, what, text):
        place = self.find(what, kind="EditText")
        if not self.ask(do="fill", at=place, text=text)["done"]:
            raise Wrong(self, f"{what!r} can't be filled in")

    def wait(self, what, seconds=30):
        self.find(what, wait=seconds)

    def gone(self, what, seconds=10):
        end = time.time() + seconds
        while any(one.startswith(what) for one in self.words()):
            if time.time() > end:
                raise Wrong(self, f"still says {what!r}")
            time.sleep(0.1)

    def back(self):
        self.shell("input keyevent BACK")

    def pin(self):
        """Answers Android when it asks whether it's the owner."""
        self.find("Enter", wait=15)
        # Its keys are there before it listens to them.
        time.sleep(0.5)
        for key in "1", "2", "3", "4", "Enter":
            self.tap(key)
        self.gone("Confirm to")

    def shot(self, name):
        path = os.path.join(self.pictures, name + ".png")
        with open(path, "wb") as file:
            file.write(self.adb("exec-out", "screencap", "-p"))

    def check(self, screen):
        """What TalkBack couldn't say or a finger couldn't hit."""
        density = int(re.findall(r"\d+", self.shell("wm density"))[-1]) / 160
        for one in self.see():
            if not one.get("click") or one["app"] != APP:
                continue
            left, top, right, bottom = one["box"]
            if not inside(self.all, one):
                self.problems.append(f"{screen}: a {one['kind']} says nothing")
            if (right - left) / density < 47.5 or (bottom - top) / density < 47.5:
                self.problems.append(f"{screen}: {inside(self.all, one)!r} is only {(right - left) / density:.0f} x {(bottom - top) / density:.0f}")

    def log(self):
        return self.adb("logcat", "-d", "-v", "brief", "-s", "Bound:*", "AndroidRuntime:E").decode(errors="replace")


class Wrong(Exception):
    def __init__(self, phone, what):
        try:
            there = " | ".join(phone.words())
        except ConnectionError as error:
            there = f"({error})"
        super().__init__(f"{phone.name}: {what}. There is: {there}")


def words(one):
    return ", ".join(dict.fromkeys(part for part in (one["says"], one["hint"], one["state"], one["error"]) if part))


def inside(all, one):
    """What it says itself, or what's in it."""
    place = all.index(one)
    return words(one) or " ".join(inside(all, other) for other in all if other["parent"] == place).strip()


def until(phone, look, what, seconds=20):
    """Waits for what `look` gives."""
    end = time.time() + seconds
    while not (found := look()):
        if time.time() > end:
            raise Wrong(phone, f"waited for {what}")
        time.sleep(0.1)
    return found


def together(*parts):
    """Runs them side by side, and passes on what went wrong."""
    wrong = []

    def run(part):
        try:
            part()
        except Exception as error:
            wrong.append(error)
    threads = [threading.Thread(target=run, args=(part,)) for part in parts]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    if wrong:
        raise wrong[0]


def say(what):
    print(f"{time.time() - START:6.1f} s  {what}", flush=True)


# The parts

def set_up(one, two):
    """A new identity on the first phone, with its words checked."""
    one.wait("Set up")
    one.shot("setup"), one.check("setup")
    one.tap("Set up")
    one.fill("Name", "")
    one.shot("name"), one.check("name")
    one.fill("Name", "First phone")
    one.tap("Continue")
    one.pin()
    one.wait("Recovery key")
    one.check("words")
    found = {int(number): word for number, word in re.findall(r"^(\d+) ([a-z]+)$", "\n".join(one.words()), re.M)}
    if len(found) < 24:
        place = next(place for place, thing in enumerate(one.all) if thing.get("scrolls"))
        one.ask(do="scroll", at=place)
        time.sleep(0.5)
        found |= {int(number): word for number, word in re.findall(r"^(\d+) ([a-z]+)$", "\n".join(one.words()), re.M)}
    assert len(found) == 24, found
    one.tap("Continue")
    one.wait("Enter words")
    asked = [int(number) for number in re.findall(r"\d+", next(one_ for one_ in one.words() if one_.startswith("Enter words")))]
    one.shot("check-words"), one.check("check-words")
    for number in asked:
        one.fill(f"Word {number}", "wrong")
    one.tap("Continue")
    one.wait("Wrong word")
    one.shot("wrong-words")
    for number in asked:
        one.fill(f"Word {number}", found[number])
    one.tap("Continue")
    one.wait("No devices")
    one.shot("no-devices"), one.check("no-devices")


def name_second(one, two):
    """What's typed stays when Android makes the window again, and going back leads to where one was."""
    two.tap("Add this phone")
    two.wait("Name this phone")
    # The first may only close the keyboard.
    while "Add this phone" not in two.words():
        two.back()
        time.sleep(0.5)
    two.tap("Add this phone")
    two.fill("Name", "Second phone")
    two.shell("cmd uimode night yes")
    time.sleep(1)
    two.wait("Second phone")
    two.shot("name-dark")
    two.shell("cmd uimode night no; settings put system accelerometer_rotation 0; settings put system user_rotation 1")
    time.sleep(1.5)
    two.wait("Second phone")
    two.shot("name-wide"), two.check("name-wide")
    two.shell("settings put system user_rotation 0")
    time.sleep(1)
    two.tap("Continue")


def join(one, two):
    """The second phone shows digits, and the first takes them."""
    one.tap("Add a device")
    two.tap("Show a code")
    two.tap("Use a code instead")
    two.wait("Enter this code")
    # Making a code takes a moment.
    digits = until(two, lambda: [re.sub(r"\D", "", text) for text in two.words() if re.fullmatch(r"(\d ?){8}", text)], "the digits")[0]
    two.shot("digits-real"), two.check("digits")
    one.tap("Enter code")
    one.fill("Code, 8 digits", digits)
    one.wait("Add Second phone?", 60)
    one.shot("ask-real")
    one.tap("Add")
    one.pin()
    two.wait("Join First phone?")
    two.shot("join-real")
    two.tap("Join")
    two.pin()
    together(lambda: one.wait("Nearby", 40), lambda: two.wait("First phone", 40))
    one.shot("home"), two.shot("home-second")


def devices(one, two):
    """Limits the second phone, then removes it."""
    one.tap("You")
    one.wait("Your name")
    one.shot("you"), one.check("you")
    one.tap("Second phone")
    one.wait("Can send")
    one.shot("device"), one.check("device")
    one.tap("Can send")
    one.pin()
    one.wait("Can send")
    one.tap("Remove")
    one.wait("Remove Second phone?")
    one.shot("remove")
    one.tap("Remove", 0)
    one.pin()
    two.wait("This phone was removed", 40)
    two.shot("removed-real")


def settings(one, two):
    one.tap("You")
    one.tap("Settings")
    one.wait("Save automatically")
    one.shot("settings"), one.check("settings")
    one.tap("Files expire after")
    one.wait("30 days")
    one.shot("expires")
    one.tap("30 days")
    one.tap("Show me to people nearby")
    one.wait("People can reach you only")
    one.tap("Back")
    one.wait("Your name")


PRETENDED = ["failed", "removed", "words", "code", "digits", "typing", "connecting", "ask-device", "ask-person", "approve", "ended", "warning", "added", "many", "problem"]


def screens(one, two):
    """Pictures of what's hard to bring about."""
    for name in PRETENDED:
        assert one.ask(do="pretend", text=name)["done"], name
        time.sleep(0.5)
        one.shot("screen-" + name), one.check(name)
        if name == "problem":
            one.tap("OK")
    one.ask(do="pretend", text="")


def permission(one, two):
    """Without the local network, Bound says so."""
    one.shell(f"pm revoke {APP} android.permission.ACCESS_LOCAL_NETWORK")
    one.driver.wait(20)
    one.start(clear=False)
    one.wait("Allow", 20)
    one.shot("network-asks")
    one.tap(next(text for text in one.words() if re.match("Don.t allow", text)))
    one.wait("Local Network is off")
    one.shot("network-off"), one.check("network-off")
    one.shell(f"pm grant {APP} android.permission.ACCESS_LOCAL_NETWORK")


PARTS = [lambda one, two: together(lambda: set_up(one, two), lambda: name_second(one, two)), join, settings, permission, devices, screens]
NAMES = ["setup", "join", "settings", "permission", "devices", "screens"]


def main():
    first, second, pictures, *wanted = sys.argv[1:]
    os.makedirs(pictures, exist_ok=True)
    one, two = Phone(first, "first", 7601, pictures), Phone(second, "second", 7602, pictures)
    wanted = wanted or NAMES
    together(*(lambda phone=phone: phone.start("setup" in wanted) for phone in (one, two)))
    say("started")
    try:
        for name, part in zip(NAMES, PARTS):
            if name in wanted:
                part(one, two)
                say(name)
    except (Wrong, ConnectionError, AssertionError) as error:
        print(f"{time.time() - START:6.1f} s  WRONG: {error}")
        for phone in (one, two):
            phone.shot(f"wrong-{phone.name}")
            try:
                print(f"{phone.name}: {' | '.join(phone.words())}\n{phone.log()[-3000:]}")
            except ConnectionError as error:
                print(error)
        sys.exit(1)
    finally:
        for phone in (one, two):
            for problem in dict.fromkeys(phone.problems):
                print("       ", problem)
            phone.shell(f"am force-stop {APP}")
            phone.driver.terminate()
            phone.adb("forward", "--remove", f"tcp:{phone.port}")


main()
