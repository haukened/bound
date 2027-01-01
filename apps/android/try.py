#!/usr/bin/env python3
"""Uses the app on two phones as people with TalkBack would: it finds everything by what it says. Takes pictures.

    try.py FIRST SECOND PICTURES [part ...]     FIRST and SECOND as in `adb devices`
    try.py release PHONE                        starts the release build, as shrinking it can break what debug builds do

Needs a debug build on both, or the release build on one, and a screen lock with the PIN 1234. It deletes the app's data
first.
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
            if hits and len(hits) > nth:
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

    def turn(self, on):
        """Puts the phone on its side, or back, and waits until the app fills the screen that way."""
        self.shell(f"settings put system accelerometer_rotation 0; settings put system user_rotation {int(on)}")
        until(self, lambda: self.see() and (self.all[0]["box"][2] > self.all[0]["box"][3]) == on, f"the screen to turn, {on}")
        time.sleep(0.5)

    def touch(self, what, nth=0, wait=10):
        """As a finger would, and not TalkBack."""
        place = self.find(what, nth, wait)
        # Until what slides in has arrived.
        while (box := self.all[place]["box"]) != self.all[place := self.find(what, nth, wait)]["box"]:
            pass
        left, top, right, bottom = box
        self.shell(f"input tap {(left + right) // 2} {(top + bottom) // 2}")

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
    saved = one.ask(do="saves")["text"]
    assert not any(word in saved for word in set(found.values()) | {"wrong"} if len(word) > 3), f"Android would keep words: {saved}"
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
    two.shell("cmd uimode night no")
    time.sleep(1)
    two.turn(True)
    two.wait("Second phone")
    two.shot("name-wide"), two.check("name-wide")
    two.turn(False)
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


def touched(one, two):
    """What was pressed doesn't stay marked. Only a keyboard has such a mark."""
    for tab in "People", "History", "You", "Home":
        one.touch(tab)
        time.sleep(0.3)
        assert not [words(thing) for thing in one.see() if thing.get("focused")], tab
    one.shot("touched")


def files(one, two):
    """Sends a file, a photo and a folder, by Android's pickers and from another app."""
    one.shell("mkdir -p /sdcard/Documents/Trip/Day; echo Hello > /sdcard/Documents/Trip/Plan.txt; echo Sun > /sdcard/Documents/Trip/Day/One.txt; echo Hello > /sdcard/Documents/Notes.txt")
    two.shell("rm -rf /sdcard/Download/Notes.txt /sdcard/Download/Trip")
    assert one.ask(do="photo", text="Photo.jpg")["done"]

    one.tap("Send")
    one.wait("Folder")
    one.shot("send-menu")
    one.tap("File")
    pick(one, "Documents", "Notes.txt")
    one.wait("Send to")
    one.shot("send-to"), one.check("send-to")
    one.tap("Expires")
    one.tap("1 day")
    one.tap("Send")
    allow(one)
    allow(two)
    two.wait("Waiting", 20)
    two.shot("waiting"), two.check("waiting")
    two.tap("Notes.txt")
    two.wait("From First phone")
    two.shot("file-asks"), two.check("file-asks")
    two.tap("Save")
    two.wait("Saved in Downloads")
    two.shot("file-saved"), two.check("file-saved")
    assert two.shell("cat /sdcard/Download/Notes.txt") == "Hello"
    one.tap("Notes.txt, Delivered")
    one.wait("To Second phone")
    one.shot("file-delivered")
    one.tap("Back")

    two.tap("Share")
    until(two, lambda: two.see() and two.all[0]["app"] != APP, "Android's own screen for sharing")
    time.sleep(1)
    two.shot("share")
    two.back()
    two.wait("Saved in Downloads")
    two.tap("Back")

    one.tap("Send")
    one.tap("Photo")
    photo(one)
    one.wait("Send to")
    one.shot("send-photo")
    one.tap("Send")
    two.wait("Waiting", 20)
    two.tap("Save ")
    found = until(two, lambda: [text for text in two.words() if re.search(r"jpg, Received", text)], "the photo")
    two.tap(found[0])
    two.wait("Saved in Photos")
    time.sleep(0.5)
    two.shot("photo-saved"), two.check("photo-saved")
    two.tap("Back")

    one.tap("Send")
    one.tap("Folder")
    pick(one, "Documents", "Trip", isFolder=True)
    one.tap("USE THIS FOLDER")
    one.tap("ALLOW")
    one.wait("Send to")
    one.wait("Trip")
    one.shot("send-folder")
    one.tap("Send")
    two.tap("Decline Trip", wait=20)
    one.wait("Trip, Not delivered, declined", 20)
    one.shot("recent"), one.check("recent")
    one.tap("History")
    one.wait("Today")
    one.shot("history"), one.check("history")
    one.tap("Home")
    one.tap("Clear")
    one.gone("Trip")


def allow(phone):
    """Android asks about notifications once the first file is on its way."""
    phone.wait("Allow Bound to send you notifications?", 20)
    phone.tap("Allow")
    phone.wait("Home")


def moving(one, two):
    """A large file, from an app that shares it, on its way and then cancelled."""
    one.shell("dd if=/dev/urandom of=/sdcard/Documents/Large.bin bs=1048576 count=300")
    two.tap("You"), two.tap("Settings"), two.tap("Save automatically"), two.tap("Home")
    share(one, "Large.bin")
    one.wait("Preparing")
    one.shot("preparing"), one.check("preparing")
    one.wait("Send to", 60)
    one.tap("Send")
    one.wait("Large.bin, Sending", 60)
    one.shot("home-sending"), one.check("home-sending")
    one.tap("Large.bin, Sending")
    one.wait("Progress")
    one.shot("file-sending"), one.check("file-sending")
    two.find("Large.bin", wait=20)
    two.shot("home-receiving")
    one.tap("Cancel")
    one.wait("Cancelled", 20)
    one.shot("file-cancelled")
    one.tap("Back")
    one.shell("rm /sdcard/Documents/Large.bin")


def share(phone, name):
    """What another app does when somebody chooses Bound in its list for sharing."""
    found = phone.shell(f"content query --uri content://media/external/file --projection _id --where \"_display_name='{name}'\"")
    place = "content://media/external/file/" + re.findall(r"_id=(\d+)", found)[-1]
    phone.shell(f"am start -a android.intent.action.SEND -t application/octet-stream --eu android.intent.extra.STREAM {place} -d {place} --grant-read-uri-permission -n {APP}/us.hauken.bound.Window")


def pick(phone, *names, isFolder=False):
    """Opens these in Android's picker for files, one inside the other, from the top. The one for folders starts there."""
    if not isFolder:
        phone.tap("Show roots", wait=20)
        phone.tap("sdk_gphone")
    for name in names:
        # Its title may say the same, above the list.
        phone.touch(name, -1, wait=20)


def photo(phone):
    """Takes the newest in Android's picker for photos."""
    phone.tap("Photo taken", wait=20)
    phone.tap("Done")


def permission(one, two):
    """Without the local network, Bound says so."""
    one.shell(f"pm revoke {APP} android.permission.ACCESS_LOCAL_NETWORK")
    one.driver.wait(20)
    one.start(clear=False)
    one.wait("Allow", 20)
    one.shot("network-asks")
    one.tap(next(text for text in one.words() if re.match("Don.t allow", text)))
    one.wait('"Nearby devices" is off')
    one.shot("network-off"), one.check("network-off")
    one.shell(f"pm grant {APP} android.permission.ACCESS_LOCAL_NETWORK")


PARTS = [lambda one, two: together(lambda: set_up(one, two), lambda: name_second(one, two)), join, touched, files, moving, settings, permission, devices, screens]
NAMES = ["setup", "join", "touched", "files", "moving", "settings", "permission", "devices", "screens"]


def release(serial):
    """The release build has nothing for tests, so Android's own tool looks at the screen."""
    import xml.etree.ElementTree as Tree
    app = "us.hauken.bound"
    phone = Phone(serial, "release", 0, "/tmp")

    def find(what, seconds=30):
        end = time.time() + seconds
        while time.time() < end:
            text = phone.adb("exec-out", "uiautomator", "dump", "/dev/tty").decode(errors="replace")
            if "<" in text:
                for one in Tree.fromstring(text[:text.rfind(">") + 1]).iter("node"):
                    if what in (one.get("text"), one.get("content-desc")):
                        return [int(number) for number in re.findall(r"\d+", one.get("bounds"))]
        raise AssertionError(f"nothing says {what!r}: {text[-3000:]}\n{phone.log()[-3000:]}")

    def tap(what):
        left, top, right, bottom = find(what)
        phone.shell(f"input tap {(left + right) // 2} {(top + bottom) // 2}")

    def is_secret():
        found = re.search(rf"Window #\d+ Window{{\S+ \S+ {app}/\S+}}:.*?(?=Window #|\Z)", phone.shell("dumpsys window windows"), re.S)
        return "SECURE" in re.search(r"fl=.*", found[0])[0]

    phone.shell(f"pm clear {app}; logcat -c; am start -W -n {app}/us.hauken.bound.Window")
    tap("Set up")
    find("Name this phone")
    assert not is_secret()
    tap("Continue")
    find("Enter")
    time.sleep(0.5)
    for key in "1", "2", "3", "4", "Enter":
        tap(key)
    find("Recovery key")
    assert is_secret(), "anybody can take pictures of the recovery words"
    # One color compresses to next to nothing.
    print(f"a picture of the recovery words has {len(phone.adb('exec-out', 'screencap', '-p'))} bytes")
    tap("Continue")
    find("Continue")
    time.sleep(1)
    assert is_secret(), "anybody can take pictures of the words that are asked"
    typing = phone.shell("dumpsys input_method")
    kind, more = (int(re.search(rf"{name}=0x([0-9a-f]+)", typing)[1], 16) for name in ("inputType", "imeOptions"))
    assert kind & 0x80090 == 0x80090 and more & 0x1000000, f"the keyboard suggests or learns: {kind:x}, {more:x}"
    phone.shell(f"am force-stop {app}")
    assert "AndroidRuntime" not in phone.log(), phone.log()
    say("release build")


def main():
    if sys.argv[1] == "release":
        return release(sys.argv[2])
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
