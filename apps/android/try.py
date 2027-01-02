#!/usr/bin/env python3
"""Uses the app on two phones as people with TalkBack would: it finds everything by what it says. Takes pictures.

    try.py FIRST SECOND PICTURES [part ...]     FIRST and SECOND as in `adb devices`
    try.py alone PHONE PICTURES [part ...]      what a single phone can do
    try.py looks FIRST SECOND PICTURES          pictures of every screen in every way that people can set up a phone
    try.py release PHONE                        starts the release build, as shrinking it can break what debug builds do
    try.py release FIRST SECOND                 adds one release build to the other, and sends a file each way

Needs a debug build on both, or the release build on one, and a screen lock with the PIN 1234. It deletes the app's data
first. RELAY is where `bound-relay` is. SCENE is the port for gRPC of the first phone's emulator, if its back camera sees
the emulator's virtual scene (-camera-back virtualscene -grpc PORT). Without it, codes are typed. "push" needs openssl, and a
build with Google's push service, which it replaces. The relay itself may ask Google then, with a made-up key. "woken" goes
after that, and ENGINE is where a debug build of `bound-engine` is.
"""
import contextlib, hashlib, json, os, re, shutil, socket, sqlite3, struct, subprocess, sys, tempfile, threading, time, zlib
import xml.etree.ElementTree as Tree

APP = "us.hauken.bound.debug"
ADB = os.path.join(os.environ.get("ANDROID_HOME", ""), "platform-tools/adb")
START = time.time()


class Phone:
    def __init__(self, serial, name, port, pictures):
        self.serial, self.name, self.port, self.pictures = serial, name, port, pictures
        self.problems = []
        self.version = int(self.shell("getprop ro.build.version.sdk"))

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
            for one in "ACCESS_LOCAL_NETWORK", "BLUETOOTH_SCAN", "BLUETOOTH_CONNECT", "CAMERA":
                self.shell(f"pm grant {APP} android.permission.{one}")
            # An earlier try may have ended in between.
            self.set_clock()
        self.shell("logcat -c")
        self.driver = subprocess.Popen([ADB, "-s", self.serial, "shell", "am", "instrument", "-w", f"{APP}/us.hauken.bound.Drive"],
                                       stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.adb("forward", f"tcp:{self.port}", "localabstract:bound-try")
        self.link = None
        # Android ends the app before it starts this, so the window comes after it.
        self.ask(do="see")
        self.open()

    def set_clock(self, ahead=0):
        self.shell(f"su 0 date @{int(time.time()) + ahead}")

    def open(self):
        self.shell(f"am start -W -n {APP}/us.hauken.bound.Window --es relay 10.0.2.2:{Relay.PORT}")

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
        """What says exactly this, or else what starts with it. If it isn't there, it may be further down."""
        end, next = time.time() + wait, time.time() + 2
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
            scrolls = [place for place, one in enumerate(self.all) if one.get("scrolls") and one["app"] == APP]
            if scrolls and time.time() > next and not self.ask(do="scroll", at=scrolls[0])["done"]:
                while self.ask(do="up", at=scrolls[0])["done"]:
                    pass
                next = time.time() + 2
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

    def is_dark(self):
        """Whether the left edge of the screen, where there's only background, is dark."""
        taken = self.adb("exec-out", "screencap")
        wide, high = struct.unpack("<2I", taken[:8])
        return max(taken[len(taken) - wide * (high - high // 2) * 4 + 16:][:3]) < 100

    def is_mirrored(self):
        """Whether the tabs go from right to left."""
        self.ask(do="pretend", text="you")
        self.wait("Settings")
        home, you = (next(one["box"][0] for one in self.all if one.get("click") and inside(self.all, one).startswith(tab)) for tab in ("Home", "You"))
        return home > you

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
        if self.version < 35:
            # It has the usual keyboard there, which isn't among what this script sees.
            self.find("Confirm to", wait=15)
            time.sleep(1)
            self.shell("input text 1234; input keyevent ENTER")
            return self.gone("Confirm to")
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
            # What's cut off where a list ends is larger.
            if any(other.get("scrolls") and (top == other["box"][1] or bottom == other["box"][3]) for other in self.all):
                continue
            if (right - left) / density < 47.5 or (bottom - top) / density < 47.5:
                self.problems.append(f"{screen}: {inside(self.all, one)!r} is only {(right - left) / density:.0f} x {(bottom - top) / density:.0f}")

    # Without what listens to this script, so that Android treats the app as it always does. It's slower.

    def leave(self):
        """Ends the app, and starts it again alone."""
        self.shell(f"am force-stop {APP}")
        self.driver.wait(20)
        self.open()
        time.sleep(2)

    def dump(self):
        """What's on the screen, and where."""
        text = self.adb("exec-out", "uiautomator", "dump", "/dev/tty").decode(errors="replace")
        if "<" not in text:
            return []
        all = Tree.fromstring(text[:text.rfind(">") + 1]).iter("node")
        return [(one.get("content-desc") or one.get("text"), [int(number) for number in re.findall(r"\d+", one.get("bounds"))]) for one in all]

    def press(self, what, seconds=30):
        end = time.time() + seconds
        while True:
            found = [box for says, box in self.dump() if says == what]
            if found:
                left, top, right, bottom = found[-1]
                return self.shell(f"input tap {(left + right) // 2} {(top + bottom) // 2}")
            if time.time() > end:
                raise AssertionError(f"{self.name}: nothing says {what!r}: {[says for says, _ in self.dump() if says]}")
            time.sleep(0.3)

    def process(self):
        return self.shell(f"pidof {APP}")

    def swipe(self):
        """Takes the app off the list of recent apps."""
        self.shell("input keyevent HOME")
        time.sleep(1)
        task = re.search(rf"taskId=(\d+): {APP}", self.shell("am stack list"))[1]
        self.shell(f"am stack remove {task}")
        end = time.time() + 10
        while APP in (there := self.shell("am stack list")):
            assert time.time() < end, f"it's still in the list of recent apps: {there}"
            time.sleep(0.3)
        say(f"  {self.name}: {'still runs' if self.process() else 'ended'}, {noticed(self)}")

    def kill(self):
        """As Android does if it needs the memory."""
        self.shell(f"su 0 kill -9 {self.process()}")

    def restart(self, unlocks=True):
        self.adb("reboot")
        time.sleep(5)
        until(self, lambda: self.shell("getprop sys.boot_completed") == "1", "the phone", 200)
        if unlocks:
            until(self, self.unlock, "the phone to take its PIN", 90)

    def unlock(self):
        # Android's page for the PIN may stay black after a restart, until the screen was off.
        self.shell("input keyevent SLEEP; sleep 1; input keyevent WAKEUP; sleep 1; wm dismiss-keyguard; sleep 1; input text 1234; input keyevent ENTER; sleep 3")
        return self.shell("getprop sys.user.0.ce_available") == "true"

    def google(self):
        """What it asked of what stands in for Google."""
        return re.findall(r"Google: (.*)", self.shell("logcat -d -s bound-try:I"))

    def log(self):
        return self.adb("logcat", "-d", "-v", "brief", "-s", "Bound:*", "AndroidRuntime:E").decode(errors="replace")


class Relay:
    """A relay for this test on this computer. Emulators reach it, and the app passes that off as https://relay.example."""
    PORT = 18290

    def __init__(self):
        self.folder = tempfile.mkdtemp(prefix="try-relay-")
        self.settings = dict(
            os.environ, BOUND_DATA_DIR=self.folder, BOUND_PUBLIC_URL="https://relay.example", BOUND_TRUSTED_PROXIES="192.0.2.1", BOUND_MIN_FREE_DISK="1GB",
            BOUND_LISTEN=f"127.0.0.1:{self.PORT}", BOUND_INTERNAL_LISTEN=f"127.0.0.1:{self.PORT + 1}")
        self.log = open(os.path.join(self.folder, "log"), "w")
        self.go_on()

    def go_on(self):
        self.runs = subprocess.Popen([os.environ["RELAY"]], env=self.settings, stdout=self.log, stderr=self.log)

    def take_key(self):
        """From now on it can push through Google. The key is made up, so Google would refuse it."""
        made = subprocess.run("openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048".split(), capture_output=True, text=True, check=True).stdout
        self.settings["BOUND_FCM_KEY_FILE"] = os.path.join(self.folder, "key.json")
        with open(self.settings["BOUND_FCM_KEY_FILE"], "w") as file:
            json.dump(dict(type="service_account", project_id="try", private_key_id="try", private_key=made, client_email="relay@try.example"), file)

    @property
    def has_key(self):
        return "BOUND_FCM_KEY_FILE" in self.settings

    def ids(self):
        """How it reaches phones."""
        with contextlib.closing(sqlite3.connect(os.path.join(self.folder, "relay.sqlite"))) as records:
            return [id.decode() for id, in records.execute("SELECT token FROM push_token")]

    def invite(self):
        """The code as text, and as the picture that the relay shows, in which a block is light."""
        said = subprocess.run([os.environ["RELAY"], "invite"], env=self.settings, capture_output=True, text=True, check=True).stdout
        picture = said.split("\n\nIn Bound")[0].strip("\n").split("\n")
        rows = [[255 * (one in full) for one in line for _ in range(8)] for line in picture for full in ("█▀", "█▄") for _ in range(8)]
        return re.search(r"^BOUND2R:.*$", said, re.M)[0], rows

    def pause(self):
        self.runs.terminate()
        self.runs.wait(20)

    def stop(self):
        self.pause()
        shutil.rmtree(self.folder)


class PC:
    """Another device of the owner's: the engine without a window, on this computer. It only knows the relay."""
    def __init__(self, relay):
        self.folder = tempfile.mkdtemp(prefix="try-pc-")
        self.settings = dict(os.environ, BOUND_TEST_RELAY=f"http://127.0.0.1:{relay.PORT}", BOUND_TEST_APART="1")

    def run(self, *what, text=""):
        done = subprocess.run([os.environ["ENGINE"], "pc", *what], input=text, cwd=self.folder, env=self.settings, capture_output=True, text=True, timeout=200)
        assert done.returncode == 0, f"the PC said: {done.stdout[-1000:]}"
        return done.stdout

    def leave(self, name, length):
        """Leaves a new file for the phone at the relay."""
        with open(os.path.join(self.folder, name), "wb") as file:
            file.write(os.urandom(length))
        assert "Sent." in self.run("leave", name)

    def sum(self, name):
        with open(os.path.join(self.folder, name), "rb") as file:
            return hashlib.md5(file.read()).hexdigest() + "  -"

    def close(self):
        shutil.rmtree(self.folder)


class Camera:
    """What the first phone's camera sees. In the emulator's virtual scene, that's a picture on a wall."""
    PORT = os.environ.get("SCENE")

    def __init__(self, phone):
        self.phone, self.folder, self.count = phone, tempfile.TemporaryDirectory(), 0
        # There may be a code from the last time, which must be gone before the app looks.
        self.see([[200] * 8] * 8)
        # In front of it, and toward it.
        self.move(0, -1.9, 0.3, 3.4)
        self.move(1, 0, 210, 0)

    def move(self, kind, *values):
        """Android's own tools can't move it, but the emulator has gRPC: setPhysicalModel {target, value {data}}."""
        data = struct.pack("<3f", *values)
        value = b"\x0a" + bytes([len(data)]) + data
        asked = b"\x08" + bytes([kind]) + b"\x1a" + bytes([len(value)]) + value
        subprocess.run(["curl", "-sf", "--http2-prior-knowledge", "-H", "content-type: application/grpc", "-H", "te: trailers", "--data-binary", "@-",
                        f"http://127.0.0.1:{self.PORT}/android.emulation.control.EmulatorController/setPhysicalModel"],
                       input=b"\0" + struct.pack(">I", len(asked)) + asked, stdout=subprocess.DEVNULL, check=True)

    def see(self, rows):
        """Puts a gray picture there, given as rows of brightness."""
        def part(name, data):
            return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))
        high, wide = len(rows), len(rows[0])
        # The emulator doesn't look again at a file that it knows.
        self.count += 1
        name = os.path.join(self.folder.name, f"{self.count}.png")
        with open(name, "wb") as file:
            file.write(b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">2I5B", wide, high, 8, 2, 0, 0, 0))
                       + part(b"IDAT", zlib.compress(b"".join(b"\0" + bytes(x for x in row for _ in range(3)) for row in rows), 1)) + part(b"IEND", b""))
        self.phone.adb("emu", "virtualscene-image", "wall", name)

    def watch(self, other, until):
        """Sees the code on the other phone's screen as it changes."""
        start, count = time.time(), 0
        while not until():
            if time.time() > start + 60:
                raise Wrong(self.phone, "the camera doesn't find the code")
            shown = [one for one in other.see() if words(one).startswith("Pairing code")]
            if not shown:
                # It was found just now.
                time.sleep(0.1)
                continue
            left, top, right, bottom = shown[0]["box"]
            all = other.adb("exec-out", "screencap")
            wide, high = struct.unpack("<2I", all[:8])
            pixels = all[len(all) - wide * high * 4:]
            self.see([pixels[(y * wide + left) * 4:(y * wide + right) * 4:4] for y in range(top, bottom)])
            count += 1
            time.sleep(0.5)
        say(f"  the camera found it after {time.time() - start:.1f} s and {count} pictures")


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
    one.key = [found[number] for number in range(1, 25)]
    one.tap("Continue")
    one.wait("Enter words")
    asked = [int(number) for number in re.findall(r"\d+", next(one_ for one_ in one.words() if one_.startswith("Enter words")))]
    one.shot("check-words"), one.check("check-words")
    for number in asked:
        one.fill(f"Word {number}", "wrong")
    one.tap("Continue")
    one.wait("Wrong word")
    one.shot("wrong-words")
    before = one.ask(do="saves")["text"]
    for number in asked:
        one.fill(f"Word {number}", found[number])
    saved = one.ask(do="saves")["text"]
    # Some of the words are also in Android's own names for things, such as "state".
    assert "wrong" not in before + saved and all(saved.count(word) == before.count(word) for word in found.values()), f"Android would keep words: {saved}"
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
    until(two, two.is_dark, "the dark look")
    two.wait("Second phone")
    two.shot("name-dark")
    two.shell("cmd uimode night no")
    until(two, lambda: not two.is_dark(), "the light look")
    two.turn(True)
    two.wait("Second phone")
    two.shot("name-wide"), two.check("name-wide")
    two.turn(False)
    two.tap("Continue")


def join(one, two):
    """The second phone shows digits, and the first takes them."""
    one.tap("Add a device")
    two.wait("Camera.")
    two.tap("Enter code")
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
    one.wait("Add a relay", 40)
    two.wait("First phone", 40)
    two.shot("home-second")


def add_relay(one, two):
    """The last step of setting up. The camera sees the relay's code, or it's typed."""
    text, picture = one.relay.invite()
    if not two:
        one.tap("You")
        one.tap("Add a relay")
    one.wait("Camera.")
    one.shot("relay-scan"), one.check("relay-scan")
    one.tap("Enter code")
    one.fill("Code from your relay", "Hello")
    one.tap("Continue")
    one.wait("Not a code from a relay")
    one.shot("relay-code"), one.check("relay-code")
    if Camera.PORT:
        one.tap("Skip" if two else "Cancel")
        one.tap("You")
        one.tap("Add a relay")
        one.wait("Camera.")
        # Light on dark, as in a terminal with a white background.
        one.camera.see([[255 - x for x in row] for row in picture])
    else:
        one.fill("Code from your relay", text)
        one.tap("Continue")
    one.wait("Use relay.example?", 30)
    one.shot("relay-use"), one.check("relay-use")
    if Camera.PORT:
        # The next time, the camera would see it at once.
        one.camera.see([[200] * 8] * 8)
    one.tap("Use")
    one.pin()
    one.wait("Relay added", 20)
    one.shot("relay-added"), one.check("relay-added")
    one.tap("Done")
    one.tap("You")
    one.tap("Relay, Online", wait=20)
    one.wait("Storage")
    one.shot("relay"), one.check("relay")
    one.tap("Back")
    one.tap("Home")
    if two:
        one.wait("Nearby", 20)
        one.shot("home")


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
    # It stays like that.
    two.shell(f"am force-stop {APP}"), two.driver.wait(20), two.start(clear=False)
    two.wait("This phone was removed", 20)


def people(one, two):
    """The second phone gets an identity of its own, and both add each other. Then one sends the other a file."""
    two.tap("Start again")
    two.pin()
    two.tap("Set up")
    two.fill("Name", "Anna's phone")
    two.tap("Continue")
    two.pin()
    two.tap("Later")
    two.tap("People")
    two.wait("No people")
    two.shot("no-people"), two.check("no-people")
    for phone, name in (one, "Sam"), (two, "Anna"):
        phone.tap("People")
        phone.tap("Add a person")
        phone.wait("Your name")
        phone.fill("Name", name)
        if phone is one:
            phone.shot("own-name"), phone.check("own-name")
        phone.tap("Continue")
        phone.wait("Camera.")
    two.shot("scan-person"), two.check("scan-person")
    two.tap("Show my code")
    two.wait("Pairing code")
    if Camera.PORT:
        one.camera.watch(two, lambda: "Add Anna?" in one.words())
    else:
        two.tap("Use a code instead")
        digits = until(two, lambda: [re.sub(r"\D", "", text) for text in two.words() if re.fullmatch(r"(\d ?){8}", text)], "the digits")[0]
        one.tap("Enter code")
        one.fill("Code, 8 digits", digits)
    one.wait("Add Anna?", 60), two.wait("Add Sam?", 20)
    together(*(lambda phone=phone: (phone.tap("Add"), phone.pin()) for phone in (one, two)))
    one.wait("Anna added", 30), two.wait("Sam added", 30)
    one.shot("person-added"), one.check("person-added")
    two.tap("Done")
    one.tap("Done")
    one.wait("Anna, Nearby", 20)
    one.shot("people"), one.check("people")
    one.tap("Anna")
    one.wait("Sends through")
    one.shot("person"), one.check("person")
    one.tap("Name")
    one.wait("Only your devices show it.")
    one.fill("Name", "Anna B.")
    one.shot("rename"), one.check("rename")
    one.tap("Save")
    one.wait("Name, Anna B.", 10)

    # That's only for one's own devices. A person's file asks all the same.
    two.tap("You"), two.tap("Settings"), two.tap("Save automatically")
    until(two, lambda: two.all[two.find("Save automatically", kind="Switch")].get("checked"), "the switch to be on")
    assert one.ask(do="photo", text="Covered.jpg")["done"]
    one.tap("Send")
    one.tap("Photo")
    photo(one)
    one.wait("Send to")
    one.shot("send-person"), one.check("send-person")
    one.tap("Send")
    two.tap("Home")
    two.wait("Waiting", 30)
    two.tap(two.all[two.find("Save ")]["says"].removeprefix("Save "))
    two.tap("Show preview")
    two.wait("Preview")
    time.sleep(0.5)
    two.shot("preview"), two.check("preview")
    two.tap("Save")
    two.wait("Saved in Photos", 20)
    two.tap("Back")
    one.tap("Home")


def recover(one, two):
    """The first phone forgets everything, and gets it back with the recovery key."""
    one.shell(f"am force-stop {APP}")
    one.driver.wait(20)
    one.start()
    one.tap("Use recovery key")
    one.fill("Recovery key", "abandon " * 24)
    one.tap("Continue")
    one.wait("Wrong words")
    one.shot("recover"), one.check("recover")
    one.fill("Recovery key", " ".join(one.key))
    one.tap("Continue")
    one.fill("Address", "not an address")
    one.tap("Continue")
    one.wait("Not an address")
    one.shot("recover-address"), one.check("recover-address")
    one.fill("Address", "relay.example")
    one.tap("Continue")
    one.wait("Name this phone", 20)
    one.fill("Name", "New phone")
    one.tap("Continue")
    one.wait("Remove lost devices")
    one.shot("lost-devices"), one.check("lost-devices")
    if not two:
        # It stays, so there's a device to send to, even if it never answers.
        one.tap("First phone")
    one.tap("Continue")
    one.pin()
    if two:
        one.wait("Your people", 30)
        one.shot("check-people"), one.check("check-people")
        one.tap("Keep all")
    while "Recovered" not in one.words():
        if any(text.startswith("Confirm to") for text in one.words()):
            one.pin()
        time.sleep(0.3)
    one.shot("recovered"), one.check("recovered")
    one.tap("Done")


def ending(one, two):
    """The log and the licenses, and then the identity goes."""
    if one.relay.has_key:
        one.shell(f"pm grant {APP} android.permission.POST_NOTIFICATIONS")
        pretend_google(one, "end")
        until(one, lambda: any(id.startswith("end") for id in one.relay.ids()), "an ID at the relay", 30)
    one.tap("You")
    one.tap("Settings")
    one.tap("Licenses")
    one.wait("Kotlin's standard library")
    one.shot("licenses"), one.check("licenses")
    one.tap("Back")
    one.tap("Debug logging")
    one.wait("Debug logging, Off after 24 hours")
    one.tap("Share log")
    one.wait("It has no names")
    time.sleep(0.5)
    one.shot("log"), one.check("log")
    one.tap("Share")
    until(one, lambda: one.see() and one.all[0]["app"] != APP, "Android's own screen for sharing")
    time.sleep(1)
    one.shot("log-share")
    one.back()
    one.wait("It has no names")
    one.tap("Back")
    one.tap("Delete my identity")
    one.wait("Delete your identity?")
    one.shot("delete"), one.check("delete")
    one.tap("Delete")
    one.pin()
    one.wait("Set up", 30)
    if one.relay.has_key:
        until(one, lambda: not one.relay.ids() and "ended" in one.google(), "the end of push")


def lock(one, two):
    """A phone without a screen lock can't confirm changes, and a new lock doesn't help. So it starts over."""
    def open_again():
        # That's when the engine asks for the lock.
        one.shell("input keyevent HOME")
        # Android may take its time to tell the window that it's gone.
        until(one, lambda: "mStopped=true" in one.shell(f"dumpsys activity {APP}/us.hauken.bound.Window"), "the window to be gone")
        one.shell(f"am start -n {APP}/us.hauken.bound.Window")
    # Otherwise Android asks as soon as there's a file.
    one.shell(f"pm grant {APP} android.permission.POST_NOTIFICATIONS")
    # The question goes away once the button behind it changed.
    one.ask(do="pretend", text="lock-key")
    one.tap("Set up again")
    one.wait("Do you have your recovery key?")
    one.shot("set-up-again"), one.check("set-up-again")
    one.ask(do="pretend", text="lock-over")
    one.wait("Start over")
    one.gone("Do you have")
    one.ask(do="pretend", text="")
    one.tap("Set up")
    one.tap("Continue")
    one.pin()
    one.tap("Later")
    one.wait("Add a device")
    try:
        one.shell("locksettings clear --old 1234")
        open_again()
        # Android deletes the key at once.
        one.wait("This phone can't confirm changes anymore")
        one.gone("Add a device")
        one.shot("no-key"), one.check("no-key")
        one.tap("This phone can't confirm changes anymore")
        one.wait("Nothing can bring your identity back")
        one.tap("Start over")
        # There's no lock to ask for, and this needs no key.
        one.tap("Set up")
        one.tap("Continue")
        one.wait("No screen lock")
        one.shot("no-lock"), one.check("no-lock")
        one.tap("OK")
    finally:
        one.shell("locksettings set-pin 1234")
    open_again()
    one.tap("Continue")
    one.pin()
    one.tap("Later")
    one.wait("Add a device")
    # A new lock doesn't bring the key back.
    one.shell("locksettings clear --old 1234")
    one.shell("locksettings set-pin 1234")
    open_again()
    one.tap("This phone can't confirm changes anymore")
    one.wait("Nothing can bring your identity back")
    one.shot("lock-lost"), one.check("lock-lost")
    one.tap("Start over")
    one.pin()
    one.wait("Use recovery key")


def settings(one, two):
    one.tap("You")
    one.tap("Settings")
    one.wait("Save automatically")
    one.wait("While Bound is closed, it can't notify you.")
    one.shot("settings"), one.check("settings")
    one.tap("Files expire after")
    one.wait("30 days")
    one.shot("expires")
    one.tap("30 days")
    one.tap("Show me to people nearby")
    one.wait("People can reach you only")
    one.tap("Show me to people nearby")
    one.gone("Show me to people nearby, People can")
    one.tap("Back")
    one.wait("Your name")


def noticed(phone):
    """The title of every notification that Bound has now."""
    all = phone.shell("dumpsys notification --noredact").split("NotificationRecord(")[1:]
    return [title for one in all if f"pkg={APP} " in one for title in re.findall(r"android.title=String \((.*)\)", one)[:1]]


def nearby(one, two):
    """Without Bluetooth, adding still works on the same Wi-Fi. Without the local network, it can't."""
    bluetooth, network = ["BLUETOOTH_SCAN", "BLUETOOTH_CONNECT"], ["ACCESS_LOCAL_NETWORK"]
    try:
        for lost, says, name in (bluetooth, "Connect both devices to the same Wi-Fi.", "bluetooth"), (bluetooth + network, "Bound can't find the other device.", "nearby"):
            for permission in lost:
                one.shell(f"pm revoke {APP} android.permission.{permission}")
                # Android gives back a part by itself while the owner allows another, unless they refused it for good.
                one.shell(f"pm {'set' if name == 'bluetooth' else 'clear'}-permission-flags {APP} android.permission.{permission} user-fixed user-set")
            one.driver.wait(20)
            one.start(clear=False)
            one.tap("Add a device")
            if name == "nearby":
                one.wait("Allow", 20)
                one.shot("nearby-asks")
                one.tap(next(text for text in one.words() if re.match("Don.t allow", text)))
            one.tap("Enter code")
            one.wait(f'"Nearby devices" is off, {says}')
            one.tap("Show a code")
            one.wait(f'"Nearby devices" is off, {says}')
            one.shot(f"{name}-off"), one.check(f"{name}-off")
            one.tap("Cancel")
    finally:
        for permission in bluetooth + network:
            one.shell(f"pm clear-permission-flags {APP} android.permission.{permission} user-fixed user-set; pm grant {APP} android.permission.{permission}")


def notices(one, two):
    """Notifications open their file, and their buttons do what they say."""
    one.shell(f"pm grant {APP} android.permission.POST_NOTIFICATIONS")
    for what in "Save", "Decline", "From My Mac":
        one.ask(do="pretend", text="home")
        one.shell("input keyevent HOME")
        until(one, lambda: one.see() and all(thing["app"] != APP for thing in one.all), "the window to be gone")
        one.ask(do="notice")
        until(one, lambda: "From My Mac" in noticed(one), "the notification")
        one.shell("cmd statusbar expand-notifications")
        one.wait("From My Mac")
        time.sleep(1)
        one.shot("notice")
        one.tap(what)
        until(one, lambda: "From My Mac" not in noticed(one), "no notification")
        if what == "Save":
            # Android lets Bound go on for that, even if it's closed.
            until(one, lambda: "Moving files" in noticed(one), "what shows that it goes on")
            # One of the files that it shows here never stops.
            one.ask(do="pretend", text="")
            until(one, lambda: "Moving files" not in noticed(one), "Bound to be done", 30)
        if what != "From My Mac":
            # The engine was asked, and it doesn't know that file.
            one.ask(do="pretend", text="")
            one.open()
            one.wait({"Save": "Not saved, no longer available", "Decline": "Not declined, no longer available"}[what]), one.tap("OK")
    one.wait("From Anna")
    one.shot("notice-opened")
    # Where the owner hides what's private, the lock screen names nobody.
    one.shell("settings put secure lock_screen_show_notifications 1; settings put secure lock_screen_allow_private_notifications 0; input keyevent HOME")
    until(one, lambda: one.see() and all(thing["app"] != APP for thing in one.all), "the window to be gone")
    one.ask(do="notice")
    until(one, lambda: "From My Mac" in noticed(one), "the notification")
    one.shell("input keyevent SLEEP"), time.sleep(2), one.shell("input keyevent WAKEUP"), time.sleep(2)
    shown = " ".join(one.words())
    one.shot("notice-locked")
    assert "My Mac" not in shown and "Notes.txt" not in shown, shown
    assert "A file is waiting" in shown, shown
    one.shell("settings put secure lock_screen_allow_private_notifications 1; wm dismiss-keyguard; sleep 1; input text 1234; input keyevent ENTER"), time.sleep(2)
    one.open()
    one.ask(do="pretend", text="")


def choose(phone, *names):
    """Shares several files from Android's own app for files."""
    phone.shell("am start -W -a android.intent.action.VIEW -d content://com.android.externalstorage.documents/document/primary%3ADocuments -t vnd.android.document/directory")
    time.sleep(2)
    for count, name in enumerate(names, 1):
        # The list may still be coming.
        while f"{count} selected" not in phone.words():
            place = phone.find(name, -1)
            left, top, right, bottom = phone.all[place]["box"]
            x, y = (left + right) // 2, (top + bottom) // 2
            phone.shell(f"input swipe {x} {y} {x} {y} 1000")
            time.sleep(1)
    phone.tap("Share")
    phone.wait(f"Sharing {len(names)} ", 20)
    # Bound may be further down in it.
    phone.shell("input swipe 500 1800 500 600 300")
    phone.touch("Bound", wait=20)


def shared(one, two):
    """Several files at once from Android's own app for files, by its own list of apps. They go on after the owner leaves."""
    one.shell("echo Hello > /sdcard/Documents/Notes.txt; dd if=/dev/urandom of=/sdcard/Documents/Large.bin bs=1048576 count=200")
    choose(one, "Notes.txt", "Large.bin")
    one.wait("2 files", 60)
    one.shot("send-several"), one.check("send-several")
    if not two:
        # There are no keys of the other device, so nothing can be sent to it.
        one.tap("Cancel")
        return one.shell("rm /sdcard/Documents/Notes.txt /sdcard/Documents/Large.bin")
    two.shell("rm -f /sdcard/Download/Notes.txt /sdcard/Download/Large.bin")
    one.tap("Send")
    two.tap("Save Notes.txt", wait=60)
    two.tap("Save Large.bin", wait=60)
    one.wait("Large.bin, Sending", 60)
    for phone in (one, two):
        phone.shell("input keyevent HOME")
    time.sleep(1)
    for phone in (one, two):
        assert "Moving files" in noticed(phone), (phone.name, noticed(phone))
    there = "ls -s /sdcard/Download/Large.bin"
    until(two, lambda: two.shell(there)[:1].isdigit(), "the large file", 180)
    say("  it came while both were closed")
    for phone in (one, two):
        until(phone, lambda: "Moving files" not in noticed(phone), "Bound to be done", 60)
    assert one.shell("cat /sdcard/Documents/*.* | md5sum") == two.shell("cat /sdcard/Download/Large.bin /sdcard/Download/Notes.txt | md5sum")
    print(noticed(one), noticed(two))
    for phone in (one, two):
        phone.open()
        phone.wait("Home")


def give(one, folder, name="Same.bin", kind="application/octet-stream"):
    """What another app does with one of several files with the same name."""
    where = f"_display_name='{name}' AND relative_path LIKE '%{folder}/'"
    found = until(one, lambda: re.findall(r"_id=(\d+)", one.shell(f"content query --uri content://media/external/file --projection _id --where \"{where}\"")), name)
    place = f"content://media/external/file/{found[-1]}"
    return start(one, f"--eu android.intent.extra.STREAM {place} -d {place} -t {kind} --grant-read-uri-permission")


def start(one, more):
    return one.shell(f"am start -a android.intent.action.SEND {more} -n {APP}/us.hauken.bound.Window 2>&1")


def copied(one):
    return one.shell(f"su 0 find /data/data/{APP}/no_backup/picked -type f").split()


def picks(one, two):
    """Each thing that's shared is on its own, also right after another with the same name, and whatever the other app does."""
    def made(folder, size):
        one.shell(f"mkdir -p /sdcard/Documents/{folder}; dd if=/dev/urandom of=/sdcard/Documents/{folder}/Same.bin bs=1048576 count={size}")
        return one.shell(f"md5sum < /sdcard/Documents/{folder}/Same.bin")

    def came(count):
        names = ["Same.bin"] + [f"Same ({number}).bin" for number in range(2, count + 1)]
        until(two, lambda: two.shell("ls /sdcard/Download | grep -c ^Same") == str(count), f"{count} files", 90)
        return sorted(two.shell("cd /sdcard/Download; for one in Same*.bin; do md5sum < \"$one\"; done").split("\n"))

    two.shell("rm -f /sdcard/Download/Same*")
    sums = [made("One", 3), made("Two", 150), made("Three", 2)]

    # One right after the other: only the last one goes.
    give(one, "One"), give(one, "Three")
    one.wait("Send to", 30)
    until(one, lambda: len(copied(one)) == 1, "only one copy")
    one.wait("2 MB")
    one.tap("Send")
    two.tap("Save Same.bin", wait=30)
    assert came(1) == [sums[2]], "the wrong file went"

    # One that's shared while another is still encrypted changes nothing about that.
    give(one, "Two")
    one.wait("150 MB", 60)
    one.tap("Send")
    give(one, "One")
    one.wait("3 MB", 60)
    two.tap("Save Same.bin", wait=60)
    assert came(2) == sorted([sums[2], sums[1]]), "the wrong file went"
    one.wait("3 MB"), one.tap("Send")
    two.tap("Save Same.bin", wait=60)
    assert came(3) == sorted(sums), "the wrong file went"
    until(one, lambda: not copied(one), "no copy")

    say("  each on its own")

    # What isn't from another app, and what's no file at all. Android already refuses some of it.
    for more in (f"--eu android.intent.extra.STREAM content://{APP}.log/log", f"--eu android.intent.extra.STREAM content://0@{APP}.log/log",
                 f"--eu android.intent.extra.STREAM file:///data/user/0/{APP}/no_backup/bound/settings", "--es android.intent.extra.STREAM hello",
                 "--ei android.intent.extra.STREAM 5", "--esa android.intent.extra.STREAM a,b", ""):
        before, answer = one.process(), start(one, "-t text/plain " + more)
        if "SecurityException" not in answer:
            one.wait("Not sent, file can't be read", 10), one.tap("OK")
        assert one.process() == before and not copied(one), (more, answer)
        assert "hello" not in one.log() and "no_backup" not in one.log() and "log/log" not in one.log(), one.log()
    say("  nothing else")

    # Another app that never answers keeps nobody waiting.
    start(one, "-t text/plain --eu android.intent.extra.STREAM content://odd/silent")
    one.wait("Preparing")
    give(one, "One")
    one.wait("3 MB", 20), one.tap("Cancel")
    start(one, "-t text/plain --eu android.intent.extra.STREAM content://odd/silent")
    one.wait("Preparing"), one.tap("Cancel"), one.wait("Home")
    # One that never stops doesn't fill the phone.
    free = int(one.shell("df -k /data | tail -1").split()[3]) // 1024
    one.shell(f"su 0 fallocate -l {free - 1000}M /data/local/tmp/full")
    try:
        start(one, "-t text/plain --eu android.intent.extra.STREAM content://odd/endless")
        one.wait("Not sent, storage full", 90)
        assert int(one.shell("df -k /data | tail -1").split()[3]) // 1024 > 300
        one.tap("OK")
        until(one, lambda: not copied(one), "no copy")
    finally:
        one.shell("su 0 rm /data/local/tmp/full")
    one.shell("rm -r /sdcard/Documents/One /sdcard/Documents/Two /sdcard/Documents/Three"), two.shell("rm -f /sdcard/Download/Same*")
    for phone in (one, two):
        phone.tap("Clear") if "Clear" in phone.words() else None


def chosen(one, two):
    """Whoever was chosen for one thing isn't for the next one, and that has its own picture."""
    def chosen():
        one.see()
        return [inside(one.all, thing) for thing in one.all if thing.get("checked")]

    def color():
        """In the middle of the small picture of what's picked."""
        left, top, right, bottom = one.all[one.find("Same.jpg")]["box"]
        taken = one.adb("exec-out", "screencap")
        wide, high = struct.unpack("<2I", taken[:8])
        place = len(taken) - wide * high * 4 + (wide * ((top + bottom) // 2) + wide // 7) * 4
        return ["red", "green", "blue"][max(range(3), key=lambda part: taken[place + part])]

    assert one.ask(do="photo", text="Same.jpg", folder="Pictures/One", color="#ff0000")["done"]
    assert one.ask(do="photo", text="Same.jpg", folder="Pictures/Two", color="#0000ff")["done"]
    give(one, "One", "Same.jpg", "image/jpeg")
    one.wait("Send to", 30), time.sleep(1)
    assert chosen() == [], chosen()
    who = next(thing["says"] for thing in one.all if thing.get("checkable"))
    one.tap(who)
    until(one, lambda: len(chosen()) == 1, "somebody to be chosen")
    assert color() == "red", color()
    give(one, "Two", "Same.jpg", "image/jpeg")
    until(one, lambda: chosen() == [], "nobody to be chosen")
    assert not next(thing for thing in one.all if inside(one.all, thing) == "Send").get("on")
    until(one, lambda: color() == "blue", "the other picture", 5)
    one.shot("send-next")
    one.tap("Cancel")
    until(one, lambda: not copied(one), "no copy")


def hidden(one, two):
    """No picture shows a code or recovery words: no screenshot, not Android's list of recent apps, and not during a swipe back."""
    # Else, Android asks as soon as there are files, and those screens have some.
    one.shell(f"pm grant {APP} android.permission.POST_NOTIFICATIONS")
    one.ask(do="secret", text="on")
    try:
        for name in SECRET + ["home"]:
            assert one.ask(do="pretend", text=name)["done"], name
            time.sleep(0.8)
            assert is_black(one) == (name != "home"), f"a picture of {name} is {'' if name == 'home' else 'not '}black"
        # Android takes the picture for that list when Bound is left. A plain one has one color.
        for name in "home", "code", "digits", "words":
            one.ask(do="pretend", text=name), time.sleep(0.8)
            one.shell("input keyevent HOME"), time.sleep(1.5), one.shell("input keyevent APP_SWITCH"), time.sleep(2)
            one.shot(f"recents-{name}")
            taken = one.adb("exec-out", "screencap")
            wide, high = struct.unpack("<2I", taken[:8])
            start = len(taken) - wide * high * 4
            colors = {taken[start + (y * wide + x) * 4:][:3] for y in range(high * 3 // 10, high * 6 // 10, 7) for x in range(wide * 35 // 100, wide * 65 // 100, 5)}
            assert (len(colors) > 8) == (name == "home"), f"{name}: {len(colors)} colors in the list of recent apps"
            one.open(), one.wait("Home") if name == "home" else time.sleep(1)
        # The words that were typed are below the screen for the relay's address.
        if one.version >= 34:
            # Without animations, a swipe shows nothing of it.
            one.shell("settings put global animator_duration_scale 1"), time.sleep(1)
            one.ask(do="pretend", text="recover-address"), one.wait("Enter your relay's address"), time.sleep(1)
            # The first way back only closes the keyboard.
            one.back(), time.sleep(1), one.wait("Enter your relay's address")
            assert not is_black(one)
            size = [int(part) for part in re.findall(r"\d+", one.shell("wm size"))[-2:]]
            one.shell("input motionevent DOWN 1 1200; " + "; ".join(f"input motionevent MOVE {x} 1200" for x in range(20, size[0] // 2, 60)))
            time.sleep(0.5)
            # Android's own arrow is in the middle.
            isBlack = is_black(one, top=0.6)
            one.shell("; ".join(f"input motionevent MOVE {x} 1200" for x in range(size[0] // 2, 0, -60)) + "; input motionevent MOVE 1 1200; input motionevent UP 1 1200")
            one.wait("Enter your relay's address"), time.sleep(1)
            assert isBlack, "a swipe back shows the words"
            assert not is_black(one), "it's still hidden after the swipe"
    finally:
        one.shell("settings put global animator_duration_scale 0")
        one.ask(do="secret", text="off"), one.ask(do="pretend", text="")


def told(one, two):
    """Files that come while the window is closed, answered from their notifications."""
    def send():
        share(one, "Notes.txt")
        one.wait("Send to", 30)
        one.tap("Send")
        one.gone("Send to", 20)

    def come():
        until(one, lambda: "From First phone" in noticed(two), "the notification", 60)

    def press(what):
        two.shell("cmd statusbar expand-notifications")
        time.sleep(1.5)
        two.press(what)

    def is_saved():
        return two.shell("cat /sdcard/Download/Notes.txt") == "Hello"

    one.shell("echo Hello > /sdcard/Documents/Notes.txt")
    two.shell("rm -f /sdcard/Download/Notes.txt")
    two.leave()
    two.shell("input keyevent HOME")
    send(), come()
    two.shell("cmd statusbar expand-notifications"), time.sleep(1.5)
    two.shot("told")
    press("Save")
    until(one, is_saved, "the file", 30)
    until(one, lambda: "From First phone" not in noticed(two), "no notification")

    send(), come()
    press("Decline")
    one.wait("Notes.txt, Not delivered, declined", 30)

    # Whoever holds the phone has to unlock it first.
    for what in "Save", "Decline":
        two.shell("rm -f /sdcard/Download/Notes.txt")
        send(), come()
        two.shell("input keyevent SLEEP"), time.sleep(2), two.shell("input keyevent WAKEUP"), time.sleep(2)
        two.shot(f"told-locked-{what}")
        press(what)
        time.sleep(2)
        assert "From First phone" in noticed(two) and not is_saved(), f"{what} didn't wait for the PIN"
        two.shell("input text 1234"), two.shell("input keyevent ENTER")
        if what == "Save":
            until(one, is_saved, "the file", 30)
        else:
            one.wait("Notes.txt, Not delivered, declined", 30)
        one.tap("Clear")
        two.shell("input keyevent HOME")

    # Android may end Bound while the notification stays.
    for what in "Save", "From First phone":
        two.shell("rm -f /sdcard/Download/Notes.txt")
        send(), come()
        before = two.process()
        two.shell(f"input keyevent HOME; su 0 kill -9 {before}")
        time.sleep(1)
        assert before not in two.process().split() and "From First phone" in noticed(two), (two.process(), noticed(two))
        press(what)
        if what == "Save":
            until(one, is_saved, "the file, with Bound started for it", 60)
            say("  saved by a Bound that had ended")
        time.sleep(3)
        two.shot("told-" + ("saved" if what == "Save" else "opened"))
    text = two.adb("exec-out", "uiautomator", "dump", "/dev/tty").decode(errors="replace")
    assert "From First phone" in text and "Notes.txt" in text and "Decline" in text, text[-3000:]
    two.start(clear=False)
    two.tap("Decline Notes.txt")
    one.wait("Notes.txt, Not delivered, declined", 30)


def exchange(one, two):
    """Several files, a photo and a folder, from each phone to the other: first without the relay, then only through it."""
    def sums(phone, where):
        return sorted(line.split()[0] for line in phone.shell(f"find {where} -type f -exec md5sum {{}} +").splitlines())

    for phone in (one, two):
        phone.shell("rm -rf /sdcard/Documents/* /sdcard/Download/*; mkdir -p /sdcard/Documents/Trip/Day; "
                    "for f in Small.bin Trip/One.bin Trip/Day/Two.bin; do head -c 70000 /dev/urandom > /sdcard/Documents/$f; done; head -c 20000000 /dev/urandom > /sdcard/Documents/Middle.bin")
        assert phone.ask(do="photo", text=f"{phone.name}.jpg")["done"]
        phone.shell(f"cp /sdcard/Pictures/{phone.name}.jpg /sdcard/Documents/Shot.jpg; head -c 32 /dev/urandom >> /sdcard/Documents/Shot.jpg")
    for hasRelay in False, True:
        for giver, taker in (one, two), (two, one):
            how = f"{'relay' if hasRelay else 'direct'}, from the {giver.name}"
            if hasRelay:
                taker.shell(f"am force-stop {APP}")
                taker.driver.wait(20)
            else:
                one.relay.pause()
            taker.shell("rm -rf /sdcard/Download/* /sdcard/Pictures/Shot*")
            choose(giver, "Middle.bin", "Shot.jpg", "Small.bin")
            giver.wait("3 files", 60)
            giver.tap("Send")
            giver.gone("Send to", 30)
            giver.tap("Send"), giver.tap("Folder")
            pick(giver, "Documents", "Trip", isFolder=True)
            # The button is there for the folder above too.
            giver.wait("Day")
            giver.tap("USE THIS FOLDER"), giver.tap("ALLOW")
            # Before that, the picker may still show the folder's name.
            giver.wait("Send to", 60), giver.wait("Trip"), giver.tap("Send")
            giver.gone("Send to", 30)
            if hasRelay:
                # All of it is there once nothing waits or moves.
                until(giver, lambda: not [text for text in giver.words() if re.search("Waiting|Sending|Preparing", text)], "the relay to have it", 90)
                giver.shell(f"am force-stop {APP}")
                giver.driver.wait(20)
                taker.start(clear=False)
            for name in "Middle.bin", "Shot.jpg", "Small.bin", "Trip":
                taker.tap(f"Save {name}", wait=60)
            until(taker, lambda: sums(taker, "/sdcard/Download") == sorted(sums(giver, "/sdcard/Documents/*.bin") + sums(giver, "/sdcard/Documents/Trip")), f"the same files, {how}", 90)
            assert taker.shell("cd /sdcard/Download/Trip && find . -type f | sort") == "./Day/Two.bin\n./One.bin"
            until(taker, lambda: sums(taker, "/sdcard/Pictures/Shot*") == sums(giver, "/sdcard/Documents/Shot.jpg"), f"the same photo, {how}")
            if hasRelay:
                giver.start(clear=False)
            else:
                one.relay.go_on()
            for phone in (giver, taker):
                phone.tap("Home")
                until(phone, lambda: not [text for text in phone.words() if re.search("Waiting|Sending|Receiving", text)], "the end", 60)
                phone.tap("Clear")
            say(f"  {how}")


def broken(one, two, restarts=False):
    """Something ends the app in the middle of a large file. It comes all the same, once and whole."""
    def files(phone):
        return phone.shell("ls -la /sdcard/Download | grep -i large; ls -s /sdcard/Download/Large.bin")

    def left(phone):
        return phone.shell(f"su 0 find /data/data/{APP} -type f -size +1000k -not -name 'bound.sqlite*'").split()

    def rows(phone):
        return [says for says, _ in phone.dump() if says and "," in says]

    one.shell("rm -rf /sdcard/Documents/*; head -c 300000000 /dev/urandom > /sdcard/Documents/Large.bin")
    whole = one.shell("md5sum < /sdcard/Documents/Large.bin")
    for phone in (one, two):
        phone.shell(f"pm grant {APP} android.permission.POST_NOTIFICATIONS")
        phone.leave()
    ways = [("swiped away", Phone.swipe, two), ("swiped away", Phone.swipe, one), ("killed", Phone.kill, two), ("killed", Phone.kill, one)]
    for what, act, phone in [("restarted", Phone.restart, two), ("restarted", Phone.restart, one)] if restarts else ways:
        two.shell("rm -rf /sdcard/Download/*")
        share(one, "Large.bin")
        one.press("Send", 60)
        two.press("Save Large.bin", 90)
        time.sleep(2)
        assert not two.shell("md5sum < /sdcard/Download/Large.bin").startswith(whole[:32]), "it was too fast"
        act(phone)
        if what != "swiped away":
            phone.open()
        begun = time.time()

        def isThere():
            return two.shell("cat /sdcard/Download/Large.bin 2>/dev/null | md5sum") == whole
        end = time.time() + 120
        while not isThere():
            if time.time() > end and what == "swiped away":
                say(f"  {phone.name} doesn't go on by itself")
                phone.open()
                what += ", opened"
                end = time.time() + 120
            assert time.time() < end, f"{phone.name} {what}: no whole file. {files(two)} {rows(one)} {rows(two)} {left(two)}"
            time.sleep(1)
        say(f"  {phone.name} {what}: whole after {time.time() - begun:.0f} s")
        # Nothing comes a second time, and nothing stays.
        for other in (one, two):
            other.open()
        time.sleep(12)
        found = two.shell("ls -A /sdcard/Download")
        assert found == "Large.bin", found
        for other in (one, two):
            rows = [says for says, _ in other.dump() if says and says.startswith("Large.bin,")]
            assert len(rows) == 1, (other.name, rows)
            assert not left(other), left(other)
            other.press("Clear")
            time.sleep(1)
    for phone in (one, two):
        phone.start(clear=False)
        phone.wait("Home")


def restarted(one, two):
    """The same with the whole phone."""
    broken(one, two, restarts=True)


def rejoin(one, two):
    """The removed phone comes back by a scanned code. Then it's removed while it's closed, and finds out later."""
    # Nothing can go to it anymore.
    one.tap("Home")
    one.wait("No devices")
    two.tap("Start again"), two.pin()
    two.tap("Add this phone")
    two.fill("Name", "Second phone"), two.tap("Continue")
    two.wait("Camera.")
    two.tap("Enter code"), two.tap("Show a code")
    two.wait("Pairing code")
    one.tap("Add a device"), one.wait("Camera.")
    one.camera.watch(two, lambda: "Add Second phone?" in one.words())
    one.tap("Add"), one.pin()
    two.wait("Join First phone?", 30), two.tap("Join"), two.pin()
    one.wait("Second phone", 40), two.wait("First phone", 40)
    # That code would be the first thing the next search sees.
    one.camera.see([[200] * 8] * 8)
    # Each says so until it has heard from the other.
    one.wait("Second phone, Software keys", 30), two.wait("First phone, Software keys", 30)
    say("  added by a scan")
    two.shell(f"am force-stop {APP}"), two.driver.wait(20)
    if "Done" in one.words():
        one.tap("Done")
    one.tap("You"), one.tap("Second phone"), one.tap("Remove"), one.wait("Remove Second phone?"), one.tap("Remove", 0), one.pin()
    one.wait("Your name", 20)
    one.relay.pause()
    two.start(clear=False)
    # From the other phone, as the relay is away.
    two.wait("This phone was removed", 60)
    one.relay.go_on()
    one.tap("Home")


def remember(phone, what, value):
    """Ends the app, with something that Try.kt keeps for its next start. It only looks when the window is made."""
    phone.shell(f"am force-stop {APP}; am start -W -n {APP}/us.hauken.bound.Window --es {what} '{value}'; am force-stop {APP}")


def pretend_google(phone, id):
    """Starts the app again. Google would give it this ID. An empty one is a phone without Google, and "broken" a Google that fails."""
    remember(phone, "push", id)
    phone.driver.wait(20)
    phone.start(clear=False)
    phone.wait("Home")


def push(one, two):
    """What the app asks of Google and of the relay, and when. Something in the app stands in for Google."""
    relay, closed = one.relay, "While Bound is closed, it can't notify you. Open Bound to get your files."

    def look(says):
        """What the settings say, once the relay had time to answer."""
        if "Cellular use" not in " ".join(one.words()):
            one.tap("You"), one.tap("Settings")
        one.wait("Save automatically")
        if says:
            time.sleep(5)
            assert closed in one.words(), one.words()
        else:
            one.gone(closed, 30)

    one.shell(f"pm grant {APP} android.permission.POST_NOTIFICATIONS")
    pretend_google(one, "abc")
    look(True)
    assert not one.google() and not relay.ids(), f"Google was asked, but this relay can't push: {one.google()}"
    relay.pause(), relay.take_key(), relay.go_on()
    pretend_google(one, "")
    look(True)
    assert not one.google() and not relay.ids(), f"this phone is without Google: {one.google()}"
    one.shot("push-none"), one.check("push-none")
    pretend_google(one, "broken")
    look(True)
    assert one.google() == ["prepared", "asked for an ID"] or one.google() == ["asked for an ID"], one.google()
    assert not relay.ids(), relay.ids()
    say("  nothing breaks without push")

    pretend_google(one, "abc")
    look(False)
    assert relay.ids() == ["abc-0"] and one.google().count("asked for an ID") == 1, (relay.ids(), one.google())
    one.shot("push"), one.check("push")
    one.tap("Notifications")
    until(one, lambda: not relay.ids() and "ended" in one.google(), "the end of push", 30)
    look(True)
    one.tap("Notifications")
    until(one, lambda: relay.ids() == ["abc-1"], "another ID at the relay", 30)
    say("  turned off and on")

    # Android ends the app for this.
    one.shell(f"pm revoke {APP} android.permission.POST_NOTIFICATIONS")
    one.driver.wait(20)
    one.start(clear=False)
    until(one, lambda: not relay.ids() and "ended" in one.google(), "the end of push", 30)
    one.shell(f"pm grant {APP} android.permission.POST_NOTIFICATIONS")
    pretend_google(one, "abc")
    until(one, lambda: relay.ids() == ["abc-2"], "the ID once Android's settings allow it again", 30)
    say("  refused and allowed in Android's settings")

    one.kill(), one.driver.wait(20)
    one.shell(f"logcat -c; cp $(pm path {APP} | cut -d: -f2) /data/local/tmp/again.apk; pm install -r /data/local/tmp/again.apk; rm /data/local/tmp/again.apk")
    until(one, lambda: "asked for an ID" in one.google(), "Bound to ask again after an update", 60)
    until(one, lambda: relay.ids() == ["abc-2"], "the ID at the relay after the update", 30)
    say("  asked again after an update, without being opened")

    one.start(clear=False)
    one.tap("You"), one.tap("Relay, Online", wait=20), one.tap("Remove"), one.tap("Remove", -1)
    one.pin()
    until(one, lambda: not relay.ids() and "ended" in one.google(), "the end of push at the relay that was left", 30)
    say("  left the relay")
    one.tap("Home")
    add_relay(one, None)
    until(one, lambda: relay.ids() == ["abc-3"], "another ID at the relay", 30)


def woken(one, two):
    """What messages from Google do while Bound is closed. A PC of the same owner sends the files."""
    relay, pc = one.relay, PC(one.relay)
    pc.run("recover", "PC", "relay.example", text=" ".join(one.key))
    one.wait("PC", 60)

    def message():
        one.shell(f"am broadcast -n {APP}/us.hauken.bound.Message")

    def come(name):
        """The notification, and what's on it."""
        until(one, lambda: "From PC" in noticed(one), "the notification", 60)
        one.shell("cmd statusbar expand-notifications"), time.sleep(1.5)
        says = [says for says, _ in one.dump() if says]
        assert {"From PC", "Save", "Decline"} <= set(says) and any(name in text for text in says), says

    def is_saved(name):
        return one.shell(f"cat /sdcard/Download/{name} | md5sum") == pc.sum(name)

    def press(what, name):
        one.press(what)
        if what == "Save":
            until(one, lambda: is_saved(name), "the file", 60)
        else:
            assert "declined" in pc.run("status", name, "Not delivered, declined")
        until(one, lambda: not noticed(one), "no notification", 30)

    def restart():
        one.restart(unlocks=False)
        # It can't open anything yet. With Google, the message would wait.
        message(), time.sleep(10)
        assert not noticed(one), noticed(one)
        until(one, one.unlock, "the phone to take its PIN", 90)

    one.shell("rm -rf /sdcard/Download/*")
    one.leave()
    for count, (what, act) in enumerate([("killed", one.kill), ("swiped away", one.swipe), ("restarted", restart)]):
        one.shell("input keyevent HOME"), time.sleep(1)
        act()
        for answer in "Save", "Decline":
            name = f"{answer}-{count}.txt"
            pc.leave(name, 20000)
            message(), come(name)
            one.shot(f"woken-{count}-{answer}")
            press(answer, name)
            one.shell("cmd statusbar collapse")
            if one.process():
                one.kill()
        say(f"  {what}")

    # Whoever holds the phone has to unlock it first.
    for answer in "Save", "Decline":
        name = f"{answer}-locked.txt"
        one.shell("input keyevent SLEEP")
        pc.leave(name, 20000)
        message()
        until(one, lambda: "From PC" in noticed(one), "the notification", 60)
        one.shell("input keyevent WAKEUP"), time.sleep(2)
        one.press("Expand"), time.sleep(1)
        one.shot(f"woken-locked-{answer}")
        one.press(answer), time.sleep(3)
        assert "From PC" in noticed(one) and not is_saved(name), f"{answer} didn't wait for the PIN"
        one.shell("input text 1234; input keyevent ENTER")
        if answer == "Save":
            until(one, lambda: is_saved(name), "the file", 60)
        else:
            assert "declined" in pc.run("status", name, "Not delivered, declined")
        one.kill()
    say("  locked")

    # In deep sleep, Google's messages come with a few seconds in which the app may use the network.
    try:
        one.shell("svc power stayon false; dumpsys battery unplug; input keyevent SLEEP; sleep 3; dumpsys deviceidle force-idle")
        pc.leave("Asleep.txt", 20000)
        assert one.shell("dumpsys deviceidle get deep") == "IDLE"
        one.shell(f"cmd deviceidle tempwhitelist -d 10000 {APP}"), message()
        until(one, lambda: "From PC" in noticed(one), "the notification", 60)
        assert one.shell("dumpsys deviceidle get deep") == "IDLE"
    finally:
        one.shell("dumpsys deviceidle unforce; dumpsys battery reset; svc power stayon true")
    one.unlock()
    one.shell("cmd statusbar expand-notifications"), time.sleep(1.5), press("Save", "Asleep.txt")
    say("  asleep")

    relay.pause()
    one.kill()
    message()
    until(one, lambda: noticed(one) == ["A file is waiting"], "the notification without the relay", 90)
    one.shell("cmd statusbar expand-notifications"), time.sleep(1.5)
    one.shot("woken-waiting"), one.shell("cmd statusbar collapse")
    time.sleep(20)
    assert noticed(one) == ["A file is waiting"], noticed(one)
    relay.go_on()
    one.start(clear=False)
    one.wait("Home")
    until(one, lambda: not noticed(one), "no notification once Bound is open")
    say("  without the relay")

    # A file that takes longer than Android's job.
    one.tap("You"), one.tap("Settings"), one.tap("Save automatically")
    time.sleep(1)
    remember(one, "pace", 2000000), one.driver.wait(20)
    # Android would pass nothing on to an app that was stopped like that.
    one.open(), one.kill()
    pc.leave("Long.bin", 60_000_000)
    message(), time.sleep(8)
    assert not is_saved("Long.bin"), "it was too fast"
    job = f"{APP} 2"
    print(one.shell(f"cmd jobscheduler timeout {job}"))
    time.sleep(3)
    print(one.shell(f"cmd jobscheduler get-job-state {job}"), one.shell("ls -la /sdcard/Download | grep -i long"))
    # Android would wait for about half a minute.
    one.shell(f"cmd jobscheduler run {job}")
    until(one, lambda: is_saved("Long.bin"), "the rest of the file", 120)
    assert "AndroidRuntime" not in one.log(), one.log()
    remember(one, "pace", 0), one.start(clear=False)
    pretend_google(one, "")
    one.tap("You"), one.tap("Settings"), one.tap("Save automatically"), one.tap("Home")
    pc.close()


# Screens as src/debug/kotlin/Pretend.kt makes them.
EARLY = ["setup", "name", "recover", "recover-address", "lost-devices", "failed", "removed"]
PRETENDED = [
    "home", "many", "history", "history-none", "you", "device", "settings", "own-name", "replace-key", "words", "check-words", "code", "digits", "typing", "scan", "connecting",
    "ask-device", "ask-person", "approve", "ended", "warning", "added", "problem", "send", "send-waits", "file-asks", "file-moving", "file-waits", "file-failed",
    "relay-code", "relay-wrong", "relay-use", "relay-added", "relay-state", "forgotten", "people", "people-none", "person-news", "person-devices", "rename",
    "approve-people", "check-people", "person-replaces", "recovered", "conflict", "conflict-stuck", "settle", "delete", "deleting", "not-deleted",
    "lock-none", "lock-lost", "lock-others", "lock-key", "lock-over"]


def screens(phone, prefix, names):
    """Pictures of what's hard to bring about."""
    for name in names:
        assert phone.ask(do="pretend", text=name)["done"], name
        time.sleep(0.6)
        phone.shot(prefix + name), phone.check(prefix + name)
        assert not name.startswith("file-") or "Nearby" not in phone.words(), f"{name} shows Home"
        if name == "problem":
            phone.tap("OK")
    phone.ask(do="pretend", text="")


SECRET = ["words", "check-words", "replace-key", "recover", "settle", "code", "digits", "typing", "scan", "relay-code"]


def is_black(phone, top=0.1):
    """Whether a picture of the screen shows nothing, apart from Android's own bars."""
    taken = phone.adb("exec-out", "screencap")
    width, height = struct.unpack("<II", taken[:8])
    dots = taken[len(taken) - width * height * 4:]
    middle = dots[width * 4 * int(height * top):width * 4 * (height * 9 // 10)]
    return not any(middle[0::4]) and not any(middle[1::4]) and not any(middle[2::4])


def secrets(phone):
    """Nobody gets a picture of a screen with recovery words."""
    phone.ask(do="secret", text="on")
    for name in SECRET + ["home"]:
        assert phone.ask(do="pretend", text=name)["done"], name
        time.sleep(0.6)
        assert is_black(phone) == (name != "home"), f"a picture of {name} is {'' if name == 'home' else 'not '}black"
    phone.ask(do="secret", text="off")
    phone.ask(do="pretend", text="")


LOOKS = {
    "light": ("", ""),
    "dark": ("cmd uimode night yes", "cmd uimode night no"),
    "large": ("settings put system font_scale 2.0", "settings put system font_scale 1.0"),
    "contrast": ("settings put secure high_text_contrast_enabled 1", "settings put secure high_text_contrast_enabled 0"),
    "wide": ("settings put system accelerometer_rotation 0; settings put system user_rotation 1", "settings put system user_rotation 0"),
    "narrow": ("wm density 540", "wm density reset"),
    "tablet": ("wm size 1600x2560; wm density 320", "wm size reset; wm density reset"),
    "rtl": (f"cmd locale set-app-locales {APP} --locales ar", f"cmd locale set-app-locales {APP} --locales ''"),
}


def looks(one, two, wanted):
    """Each phone takes the next way that nobody has yet."""
    left = {name: LOOKS[name] for name in wanted or LOOKS}
    for phone in (one, two):
        # Otherwise Android asks as soon as there's a file.
        phone.shell(f"pm grant {APP} android.permission.POST_NOTIFICATIONS")

    def run(phone):
        while left:
            name, (on, off) = left.popitem()
            phone.shell(on)
            try:
                # Some of it only counts from the start.
                phone.shell(f"am force-stop {APP}")
                phone.driver.wait(20)
                phone.start(clear=False)
                phone.wait("Set up", 20)
                time.sleep(1)
                assert phone.is_dark() == (name == "dark"), f"it isn't {name}"
                assert phone.is_mirrored() == (name == "rtl"), f"it isn't {name}"
                screens(phone, f"{name}-", EARLY + PRETENDED)
                say(name)
            finally:
                phone.shell(off)
    secrets(one)
    say("secrets")
    together(lambda: run(one), lambda: run(two))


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
    found = until(two, lambda: [text for text in two.words() if re.search(r"jpg, Received, First", text)], "the photo")
    two.tap(found[0])
    two.wait("Saved in Photos")
    time.sleep(0.5)
    two.shot("photo-saved"), two.check("photo-saved")
    two.tap("Back")

    one.tap("Send")
    one.tap("Folder")
    pick(one, "Documents", "Trip", isFolder=True)
    # The button is there for the folder above too.
    one.wait("Day")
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
    if phone.version < 33:
        return
    phone.wait("Allow Bound to send you notifications?", 20)
    phone.tap("Allow")
    phone.wait("Home")


def moving(one, two):
    """A large file, from an app that shares it, on its way and then cancelled."""
    one.shell("dd if=/dev/urandom of=/sdcard/Documents/Large.bin bs=1048576 count=300")
    two.tap("You"), two.tap("Settings"), two.tap("Save automatically"), two.tap("Home")
    share(one, "Large.bin")
    # It's only there if copying takes longer than a moment.
    until(one, lambda: {"Preparing", "Send to"} & set(one.words()), "what to do with it")
    if "Preparing" in one.words():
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


def copies(one, two):
    """Android only lends files, so Bound copies them. No copy stays, whatever becomes of the file."""
    def left(phone):
        return phone.shell(f"su 0 find /data/data/{APP} -type f -size +1000k -not -name 'bound.sqlite*'").split()

    def none(phone, when):
        until(phone, lambda: not left(phone), f"no copy {when}, and there's {left(phone)}")

    def send(hours=None):
        share(one, "Copy.bin")
        one.wait("Send to", 30)
        assert any("/picked/" in file for file in left(one)), "there's no copy to begin with"
        if hours:
            one.tap("Expires"), one.tap(hours)
        one.tap("Send")
        one.gone("Send to", 20)
        until(one, lambda: not any("/picked/" in file for file in left(one)), "no copy once it's encrypted")

    none(one, "before"), none(two, "before")
    one.shell("dd if=/dev/urandom of=/sdcard/Documents/Copy.bin bs=1048576 count=5")
    # Its settings are still open there.
    two.tap("You"), two.tap("Save automatically"), two.tap("Home")

    share(one, "Copy.bin")
    one.wait("Send to", 30)
    one.tap("Cancel")
    none(one, "after it wasn't sent")

    share(one, "Copy.bin")
    one.wait("Send to", 30)
    assert left(one)
    one.shell(f"am force-stop {APP}")
    one.driver.wait(20)
    assert left(one), "Android deleted it by itself"
    one.start(clear=False)
    one.wait("Home", 20)
    none(one, "after Android closed Bound")

    send()
    two.tap("Save Copy.bin", wait=30)
    two.wait("Copy.bin, Received", 30), one.wait("Copy.bin, Delivered", 30)
    none(one, "after it was delivered"), none(two, "after it was saved")
    one.tap("Clear")

    send()
    two.tap("Decline Copy.bin", wait=30)
    one.wait("Copy.bin, Not delivered, declined", 30)
    none(one, "after it was declined"), none(two, "after it was declined")
    one.tap("Clear")

    send()
    two.wait("Decline Copy.bin", 30)
    one.tap("Copy.bin"), one.tap("Cancel"), one.wait("Cancelled", 20), one.tap("Back")
    none(one, "after it was cancelled")
    two.gone("Decline Copy.bin", 30)
    none(two, "after it was cancelled")
    one.tap("Clear")

    # The other phone is away, and two days pass.
    two.shell(f"am force-stop {APP}")
    two.driver.wait(20)
    send("1 day")
    assert left(one), "there's nothing to send"
    for phone in (one, two):
        phone.set_clock(2 * 86400)
    one.wait("Copy.bin, Not delivered, expired", 90)
    one.tap("Copy.bin")
    one.wait("Choose the file again")
    one.shot("file-expired"), one.check("file-expired")
    one.tap("Back")
    none(one, "after it expired")
    for phone in (one, two):
        phone.set_clock()

    # Little room is said before anything is copied.
    free = int(one.shell("df -k /data | tail -1").split()[3]) // 1024
    one.shell("dd if=/dev/urandom of=/sdcard/Documents/Large.bin bs=1048576 count=300")
    one.shell(f"su 0 fallocate -l {free - 300 - 500}M /data/local/tmp/full")
    share(one, "Large.bin")
    one.wait("Not sent,", 5)
    one.shot("storage"), one.check("storage")
    assert any(re.fullmatch(r"Not sent, \S+ [MG]B needed", text) for text in one.words()), one.words()
    assert not left(one)
    one.tap("OK")
    one.shell("su 0 rm /data/local/tmp/full; rm /sdcard/Documents/Large.bin /sdcard/Documents/Copy.bin")
    two.start(clear=False)
    two.wait("Home", 20)


def share(phone, name, app=APP):
    """What another app does when somebody chooses Bound in its list for sharing."""
    found = phone.shell(f"content query --uri content://media/external/file --projection _id --where \"_display_name='{name}'\"")
    place = "content://media/external/file/" + re.findall(r"_id=(\d+)", found)[-1]
    phone.shell(f"am start -a android.intent.action.SEND -t application/octet-stream --eu android.intent.extra.STREAM {place} -d {place} --grant-read-uri-permission -n {app}/us.hauken.bound.Window")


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
    # Android doesn't ask about one of them while it allows another.
    all = ["ACCESS_LOCAL_NETWORK", "BLUETOOTH_SCAN", "BLUETOOTH_CONNECT"]
    for permission in all:
        one.shell(f"pm revoke {APP} android.permission.{permission}")
    one.driver.wait(20)
    one.start(clear=False)
    one.wait("Allow", 20)
    one.shot("network-asks")
    one.tap(next(text for text in one.words() if re.match("Don.t allow", text)))
    one.wait('"Nearby devices" is off')
    one.shot("network-off"), one.check("network-off")
    for permission in all:
        one.shell(f"pm grant {APP} android.permission.{permission}")


PARTS = [lambda one, two: together(lambda: set_up(one, two), lambda: name_second(one, two)), join, add_relay, touched, files, shared, picks, told, exchange, broken, restarted, moving, copies, settings, permission, devices, rejoin, people, chosen, recover, hidden, ending, lock]
NAMES = ["setup", "join", "relay", "touched", "files", "shared", "picks", "told", "exchange", "broken", "restarted", "moving", "copies", "settings", "permission", "devices", "rejoin", "people", "chosen", "recover", "hidden", "ending", "lock"]


def release(serial):
    """The release build has nothing for tests, so Android's own tool looks at the screen."""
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

    def is_hidden():
        time.sleep(1)
        return is_secret() and is_black(phone)

    def told():
        """What a service that fills in forms was told. Android always tells it that there are fields, but not what's in them or what they're for."""
        return [line for line in phone.shell("logcat -d -s Filler:I | grep Filler").splitlines() if re.search(r"\|\w", line)]

    phone.shell(f"pm clear {app}; logcat -c; am start -W -n {app}/us.hauken.bound.Window")
    phone.shell(f"settings put secure autofill_service {APP}/us.hauken.bound.Filler")
    tap("Use recovery key")
    find("Enter your 24 words")
    phone.shell("input text abandon%sability%sable")
    assert is_hidden(), "anybody can take pictures of the words that are typed"
    assert "abandon" in phone.adb("exec-out", "uiautomator", "dump", "/dev/tty").decode(), "nothing was typed"
    assert not told(), told()
    phone.shell("input keyevent BACK"), phone.shell("input keyevent BACK")
    find("Set up")
    time.sleep(1)
    asked = phone.adb("exec-out", "uiautomator", "dump", "/dev/tty").decode()
    assert "autofill" not in asked, f"Android offers to save what was typed: {asked}"
    tap("Set up")
    find("Name this phone")
    assert not is_secret()
    tap("Continue")
    find("Enter")
    time.sleep(0.5)
    for key in "1", "2", "3", "4", "Enter":
        tap(key)
    find("Recovery key")
    assert is_hidden(), "anybody can take pictures of the recovery words"
    tap("Continue")
    find("Continue")
    assert is_hidden(), "anybody can take pictures of the words that are asked"
    assert not told(), told()
    typing = phone.shell("dumpsys input_method")
    kind, more = (int(re.search(rf"{name}=0x([0-9a-f]+)", typing)[1], 16) for name in ("inputType", "imeOptions"))
    assert kind & 0x80090 == 0x80090 and more & 0x1000000, f"the keyboard suggests or learns: {kind:x}, {more:x}"
    phone.shell(f"am force-stop {app}")
    phone.shell(f"am start -W -n {APP}/us.hauken.bound.PlainField")
    find("Plain")
    phone.shell("input tap 500 400"), time.sleep(1)
    phone.shell("input text abandon"), time.sleep(0.5)
    phone.shell("input keyevent BACK"), phone.shell("input keyevent BACK")
    time.sleep(1.5)
    asked = phone.adb("exec-out", "uiautomator", "dump", "/dev/tty").decode()
    assert told() and "autofill" in asked, f"the service doesn't work: {told()} {asked}"
    phone.shell("settings delete secure autofill_service")
    assert "AndroidRuntime" not in phone.log(), phone.log()
    say("release build")


def released(first, second):
    """Two release builds, without a relay, as they only take one with a certificate."""
    app = "us.hauken.bound"
    one, two = Phone(first, "first", 0, "/tmp"), Phone(second, "second", 0, "/tmp")

    def pin(phone):
        until_says(phone, "Enter")
        time.sleep(0.5)
        for key in "1", "2", "3", "4", "Enter":
            phone.press(key)

    def until_says(phone, what):
        end = time.time() + 40
        while not (found := [says for says, _ in phone.dump() if says and re.fullmatch(what, says)]):
            assert time.time() < end, f"{phone.name}: nothing says {what}: {[says for says, _ in phone.dump() if says]}"
        return found[0]

    for phone in (one, two):
        phone.shell(f"pm clear {app}; rm -f /sdcard/Download/*.bin; logcat -c")
        for permission in "ACCESS_LOCAL_NETWORK", "BLUETOOTH_SCAN", "BLUETOOTH_CONNECT", "CAMERA", "POST_NOTIFICATIONS":
            phone.shell(f"pm grant {app} android.permission.{permission}")
        phone.shell(f"mkdir -p /sdcard/Documents; head -c 30000000 /dev/urandom > /sdcard/Documents/{phone.name}.bin; am start -W -n {app}/us.hauken.bound.Window")
    for what in "Set up", "Continue":
        one.press(what)
    pin(one), one.press("Later"), one.press("Add a device")
    for what in "Add this phone", "Continue", "Enter code", "Show a code", "Use a code instead":
        two.press(what)
    digits = until_says(two, r"(\d ){7}\d").replace(" ", "")
    assert is_black(two), "anybody can take pictures of the code"
    one.press("Enter code")
    time.sleep(2)
    one.shell(f"input text {digits}")
    one.press("Add", 60), pin(one)
    two.press("Join"), pin(two)
    until_says(two, "My phone.*")
    say("added")
    for giver, taker in (one, two), (two, one):
        name = f"{giver.name}.bin"
        share(giver, name, app)
        until_says(giver, "Send to")
        giver.press("Send")
        taker.shell(f"am start -n {app}/us.hauken.bound.Window")
        taker.press(f"Save {name}", 60)
        whole, end = giver.shell(f"md5sum < /sdcard/Documents/{name}"), time.time() + 60
        while taker.shell(f"cat /sdcard/Download/{name} 2>/dev/null | md5sum") != whole:
            assert time.time() < end, f"{taker.name} didn't get it"
            time.sleep(0.5)
        say(f"from the {giver.name}")
    for phone in (one, two):
        assert "AndroidRuntime" not in phone.log(), phone.log()
        # No key is there as it is: only what the Keystore sealed, and what everybody may know.
        print(phone.shell(f"su 0 find /data/data/{app}/no_backup /data/data/{app}/files -type f -exec ls -l {{}} +"))


ALONE = {"setup": set_up, "relay": add_relay, "settings": settings, "nearby": nearby, "notices": notices, "push": push, "woken": woken, "recover": recover, "shared": shared, "hidden": hidden, "ending": ending, "lock": lock}


def main():
    if sys.argv[1] == "release":
        return release(sys.argv[2]) if len(sys.argv) == 3 else released(*sys.argv[2:])
    hasLooks, isAlone = sys.argv[1] == "looks", sys.argv[1] == "alone"
    first, second, pictures, *wanted = sys.argv[2:3] + [None] + sys.argv[3:] if isAlone else sys.argv[1 + hasLooks:]
    os.makedirs(pictures, exist_ok=True)
    one, two = Phone(first, "first", 7601, pictures), second and Phone(second, "second", 7602, pictures)
    phones = [phone for phone in (one, two) if phone]
    parts = {} if hasLooks else ALONE if isAlone else dict(zip(NAMES, PARTS))
    wanted = wanted or list(parts)
    one.relay = None if hasLooks else Relay()
    one.camera = Camera(one) if Camera.PORT else None
    try:
        together(*(lambda phone=phone: phone.start(hasLooks or "setup" in wanted) for phone in phones))
        say("started")
        if hasLooks:
            looks(one, two, wanted)
        for name, part in parts.items():
            if name in wanted:
                part(one, two)
                say(name)
    except (Wrong, ConnectionError, AssertionError) as error:
        print(f"{time.time() - START:6.1f} s  WRONG: {error}")
        if one.relay:
            print(open(os.path.join(one.relay.folder, "log")).read()[-3000:])
        for phone in phones:
            phone.shot(f"wrong-{phone.name}")
            try:
                print(f"{phone.name}: {' | '.join(phone.words())}\n{phone.log()[-3000:]}")
            except ConnectionError as error:
                print(error)
        sys.exit(1)
    finally:
        for phone in phones:
            for problem in dict.fromkeys(phone.problems):
                print("       ", problem)
            phone.shell(f"am force-stop {APP}")
            phone.driver.terminate()
            phone.adb("forward", "--remove", f"tcp:{phone.port}")
        if one.relay:
            one.relay.stop()


if __name__ == "__main__":
    main()
