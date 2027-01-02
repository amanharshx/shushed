#!/usr/bin/env python3
"""Tries the finished app the way a new user meets it, on a Mac that has never seen it.

It opens the app, answers macOS's permission prompt, plays a clip in Chrome, uses both modes, changes the sound output,
restarts macOS's audio service, turns on "Open at login", refuses the permission and gives it later, quits at many moments,
and installs this app over the last release. Then the self-test measures what the app does to the clip. It stops at the first
thing that goes wrong. Pictures and measurements go to clean-mac/.

For GitHub's machines only, because it allows itself things that a person should decide.

usage: clean-mac.py "path/to/Shushed.app"
"""

import array
import ctypes
import math
import os
import random
import shutil
import subprocess
import sys
import time
import wave
from pathlib import Path

if os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
    sys.exit("This is for a throwaway Mac, not for yours.")

APP = Path(sys.argv[1]).resolve()
OUT = Path("clean-mac").resolve()
OUT.mkdir(exist_ok=True)
RATE = 48_000
SOUND = ctypes.CDLL("/System/Library/Frameworks/CoreAudio.framework/CoreAudio")
LAST = "https://github.com/amanharshx/shushed/releases/latest/download/Shushed.zip"
PROMPT = 'process "UserNotificationCenter"'
SAID = (
    "Good evening, and welcome back to the programme. Tonight we are talking about the old harbour, and about the people "
    "who still live beside it. [[slnc 2500]] My grandfather built boats there for almost forty years. He used to say that "
    "the sea gives you nothing for free, and that every plank has to earn its place."
)


def run(*command, seconds=30):
    """What a command says. Nothing may wait for ever, and a question on the screen that nobody answers would."""
    return subprocess.run(command, capture_output=True, text=True, timeout=seconds).stdout.strip()


def on_screen(action, process='(first process whose bundle identifier is "com.amanharshx.shushed")'):
    """Reads and clicks what is on the screen, by the names that VoiceOver uses. The app's own window by default."""
    return run("osascript", "-e", f'tell application "System Events" to tell {process} to {action}')


def texts():
    return on_screen("get value of every static text of window 1")


def picture(name):
    number = len(list(OUT.glob("*.png"))) + 1
    run("screencapture", "-x", OUT / f"{number:02}-{name.replace(' ', '-')}.png")


def fail(what):
    picture("failed")
    sys.exit(f"FAILED: {what}")


def wait_for(what, happened, seconds=20):
    began = time.time()
    while not happened():
        if time.time() > began + seconds:
            fail(what)
        time.sleep(0.2)
    print(f"ok: {what} ({time.time() - began:.1f} s)", flush=True)
    picture(what)


def address(what, scope=b"glob"):
    """How macOS's sound system names a property. Python has no module for it, so this uses the C library."""
    return (ctypes.c_uint32 * 3)(int.from_bytes(what, "big"), int.from_bytes(scope, "big"), 0)


def sound_objects(thing, *what):
    size, found = ctypes.c_uint32(), (ctypes.c_uint32 * 1024)()
    SOUND.AudioObjectGetPropertyDataSize(thing, address(*what), 0, None, ctypes.byref(size))
    SOUND.AudioObjectGetPropertyData(thing, address(*what), 0, None, ctypes.byref(size), found)
    return found[: size.value // 4]


def play_through(output):
    SOUND.AudioObjectSetPropertyData(1, address(b"dOut"), 0, None, 4, ctypes.byref(ctypes.c_uint32(output)))


def open_copy(what, app, instead_of):
    """Two copies would filter each other's sound, so the newer one quits the older."""
    run("open", "-n", app)
    wait_for(what, lambda: not run("pgrep", "-f", instead_of / "Contents/MacOS")
             and "Open at login" in on_screen("get name of every checkbox of window 1"))


def started():
    return any(state in texts() for state in ("Ready", "Voices only", "Finding the main speaker", "Main speaker only"))


def first_start(whose):
    """Opens an app that macOS does not know yet, and allows it to hear others."""
    run("open", APP)
    wait_for(f"first window of {whose}", lambda: "Continue" in on_screen("get name of every button of window 1"))
    on_screen('click button "Continue" of window 1')
    wait_for(f"permission prompt for {whose}", lambda: "Allow" in on_screen("get name of every button of window 1", PROMPT))
    on_screen('click button "Allow" of window 1', PROMPT)
    wait_for(f"{whose} is ready", started)


def set_permission(allowed):
    """The switch in System Settings wants a password, so this goes into macOS's list, where the switch would put it."""
    run("sqlite3", Path.home() / "Library/Application Support/com.apple.TCC/TCC.db", f"update access set auth_value = "
        f"{2 if allowed else 0} where service = 'kTCCServiceAudioCapture' and client = 'com.amanharshx.shushed'")


def quit_app(what):
    run("osascript", "-e", 'tell application id "com.amanharshx.shushed" to quit')
    wait_for(what, lambda: not run("pgrep", "-f", APP / "Contents/MacOS"), seconds=5)


def loudness(sound):
    """In dB below full scale."""
    return 10 * math.log10(sum(x * x for x in sound) / max(len(sound), 1) + 1e-12)


def make_clip():
    """A voice over music, both equally loud, after a second of silence and four of music. Returns the voice alone."""
    run("say", "-o", OUT / "said.wav", "--data-format=LEI16@48000", SAID)
    with wave.open(str(OUT / "said.wav")) as file:
        said = array.array("h", file.readframes(file.getnframes()))
    # The same again and again, for the steps that need somebody who keeps talking.
    with wave.open(str(OUT / "long.wav"), "w") as file:
        file.setparams((1, 2, RATE, 0, "NONE", ""))
        file.writeframes(said.tobytes() * 5)
    random.seed(1)
    bars = []
    for chord in [(220, 277.2, 329.6, 440), (174.6, 220, 261.6, 349.2), (196, 246.9, 293.7, 392), (164.8, 207.7, 246.9, 329.6)]:
        for _ in range(2):
            for i in range(RATE // 2):
                t = i / RATE
                notes = sum(math.sin(math.tau * f * n * t) / n for f in chord for n in (1, 2, 4))
                drum = random.gauss(0, 1.2) * math.exp(-40 * t)
                bars.append(notes * math.exp(-2.5 * t) * min(1, i / 200) + drum)
    talking = [x / 32768 for x in said if abs(x) > 50]
    voice_gain = 10 ** ((-24 - loudness(talking)) / 20) / 32768
    music_gain = 10 ** ((-24 - loudness(bars)) / 20)
    voice = [0.0] * (5 * RATE) + [x * voice_gain for x in said] + [0.0] * (2 * RATE)
    music = [0.0 if i < RATE else bars[i % len(bars)] * music_gain for i in range(len(voice))]
    with wave.open(str(OUT / "clip.wav"), "w") as file:
        file.setparams((1, 2, RATE, 0, "NONE", ""))
        file.writeframes(array.array("h", (int(32767 * max(-1, min(1, v + m))) for v, m in zip(voice, music))).tobytes())
    return voice


def self_test(name, voice, *options):
    """How much quieter the music gets in the pauses, and how much louder the voice, both in dB. Nothing if the recorder went deaf too
    soon, or if the app fell silent."""
    folder = OUT / name
    folder.mkdir()
    run("open", "-n", "-W", APP, "--stdout", folder / "log.txt", "--stderr", folder / "errors.txt", "--args",
        "selftest", OUT / "clip.wav", folder, *options, seconds=90)
    print((folder / "log.txt").read_text() + (folder / "errors.txt").read_text())
    # Of every tenth of a second, before and after the filter.
    levels = [[float(level) for level in line.split()] for line in (folder / "levels.txt").read_text().splitlines()]
    # macOS 26 sometimes gives a tap nothing but silence from some moment on, also one of the two that record here. What they heard
    # before that still counts.
    last = [max((i for i, pair in enumerate(levels) if pair[which] > -60), default=0) for which in (0, 1)]
    log = (folder / "log.txt").read_text()
    deaf = last[0] < len(levels) - 30 or last[1] < len(levels) - 60 and "a new tap hears the app: true" in log
    # The app itself needs about six seconds to recover from the same.
    if "a new tap hears the app: false" in log and last[1] < len(levels) - 80:
        print(f"{name}: the app fell silent", flush=True)
        return None
    # The music begins one second into the clip.
    start = next((i for i, (before, _) in enumerate(levels) if before > -60), 0) - 10
    heard = min(last) - start if deaf else len(levels)
    tenth = RATE // 10
    said = [loudness(voice[i : i + tenth]) for i in range(0, len(voice), tenth)]
    # Where nobody has talked for half a second and nobody will for as long.
    pauses = [i for i in range(15, len(said) - 15) if max(said[i - 5 : i + 6]) < -70 and i < heard]
    talking = [i for i in range(len(said)) if said[i] >= -70 and i < heard]
    if deaf and (len(pauses) < 20 or len(talking) < 30):
        print(f"{name}: the recorder went deaf", flush=True)
        return None
    if len(pauses) < 20 or len(talking) < 30:
        fail(f"the clip has {len(pauses)} tenths of a second of pauses and {len(talking)} of talking")
    together = lambda levels: 10 * math.log10(sum(10 ** (level / 10) for level in levels) / len(levels))
    before, after = ([levels[start + i][which] for i in pauses] for which in (0, 1))
    gone = together(before) - together(after)
    kept = together([levels[start + i][1] for i in talking]) - together([said[i] for i in talking])
    print(f"{name}: music {gone:.0f} dB quieter in the pauses, voice {kept:+.0f} dB", flush=True)
    return gone, kept


print(run("sw_vers"), run("sysctl", "-n", "machdep.cpu.brand_string"), sep="\n", flush=True)
# GitHub turns these on. Most people have them off, and with them on the picture in the window stands still.
for less in ("reduceMotion", "reduceTransparency"):
    run("defaults", "write", "com.apple.universalaccess", less, "-bool", "false")
voice = make_clip()

first_start("a new app")
on_screen('set value of attribute "AXMinimized" of window 1 to true')
time.sleep(1)
run("open", APP)
wait_for("a minimized window comes back", lambda: on_screen('get value of attribute "AXMinimized" of window 1') == "false")

(OUT / "page.html").write_text('<title>A video</title><audio src="clip.wav" autoplay controls></audio>')
# Otherwise macOS asks whether to open an app from the internet, and waits.
run("sudo", "xattr", "-dr", "com.apple.quarantine", "/Applications/Google Chrome.app")
run("open", "-a", "Google Chrome", "--args", "--no-first-run", "--no-default-browser-check",
    "--autoplay-policy=no-user-gesture-required", f"file://{OUT}/page.html")
wait_for("voices only", lambda: "Voices only" in texts())
wait_for("chrome in the list", lambda: "Google Chrome" in on_screen("get value of every static text of scroll area 1 of window 1"))
on_screen('click menu item "Main Speaker" of menu "Play" of menu bar item "Play" of menu bar 1')
run("open", APP)
wait_for("main speaker only", lambda: "Main speaker only" in texts())

# As when headphones are plugged in and out, and when macOS restarts its audio service. Without Chrome, because the other
# output of these machines has a microphone too, and then macOS asks whether Chrome may use it.
name = texts().split("\u00b7")[1].split(",")[0].strip()


def is_on(what):
    """Whether the window names the right output. On a slow Mac it may say "Simpler filter" in that place."""
    return "Simpler filter" in texts() or (name in texts()) == (what != "another output")


run("pkill", "-x", "Google Chrome")
player = subprocess.Popen(["afplay", OUT / "long.wav"])
now = sound_objects(1, b"dOut")[0]
other = next(d for d in sound_objects(1, b"dev#") if d != now and sound_objects(d, b"stm#", b"outp"))
for what, change in (
    ("another output", lambda: play_through(other)),
    ("the first output again", lambda: play_through(now)),
    ("a new audio service", lambda: run("sudo", "killall", "coreaudiod")),
):
    change()
    # The player may not survive a new audio service.
    player.kill()
    player = subprocess.Popen(["afplay", OUT / "long.wav"])
    # Only a new filter looks for the main speaker again.
    wait_for(f"starts on {what}", lambda: "Finding the main speaker" in texts())
    wait_for(f"follows the speaker on {what}", lambda: "Main speaker only" in texts() and is_on(what))
player.kill()

# macOS runs a download from a hidden folder until someone moves it. Such a copy is gone at the next login.
hidden = OUT / "AppTranslocation" / APP.name
shutil.copytree(APP, hidden, symlinks=True)
open_copy("a hidden copy takes over", hidden, instead_of=APP)
on_screen('click checkbox "Open at login" of window 1')
wait_for("it wants to be moved first", lambda: "Move Shushed first" in on_screen("get value of every static text of sheet 1 of window 1"))
open_copy("the first copy is back", APP, instead_of=hidden)

on_screen('click checkbox "Open at login" of window 1')
wait_for("open at login", lambda: any(
    "com.amanharshx.shushed" in item and "[enabled" in item for item in run("sudo", "sfltool", "dumpbtm").split("UUID:")))
quit_app("quits")

# Someone who refuses at first, allows it later, and changes their mind while the app runs.
run("tccutil", "reset", "AudioCapture", "com.amanharshx.shushed")
run("open", APP)
wait_for("first window again", lambda: "Continue" in on_screen("get name of every button of window 1"))
on_screen('click button "Continue" of window 1')
wait_for("permission prompt again", lambda: "Allow" in on_screen("get name of every button of window 1", PROMPT))
on_screen('click (first button of window 1 whose name starts with "Don")', PROMPT)
wait_for("refused", lambda: "hear your apps" in texts())
if int(run("sw_vers", "-productVersion").split(".")[0]) < 27:
    set_permission(True)
    wait_for("starts by itself once allowed", started)
    time.sleep(3)  # Main Speaker begins with the filter of Voices. Until it has its own, choosing Voices changes nothing.
    set_permission(False)
    on_screen('click menu item "Voices" of menu "Play" of menu bar item "Play" of menu bar 1')
    wait_for("starts no filter that would hear nothing", lambda: "hear your apps" in texts())
    set_permission(True)
    wait_for("starts by itself again", started)
else:
    # Since macOS 27, no other program can write into macOS's list. So macOS has to ask once more.
    quit_app("quits without the permission")
    run("tccutil", "reset", "AudioCapture", "com.amanharshx.shushed")
    first_start("an app that was refused before")
    on_screen('click menu item "Voices" of menu "Play" of menu bar item "Play" of menu bar 1')
on_screen('click menu item "Main Speaker" of menu "Play" of menu bar item "Play" of menu bar 1')
quit_app("quits while it starts")
# At any moment, also while another thread loads the speaker model.
for moment in (0.3, 0.6, 0.9, 1.2, 1.5):
    run("open", APP)
    time.sleep(moment)
    quit_app(f"quits after {moment} s")

# An update. This app takes the place of the last release, which already has the permission. macOS keeps the permission if this
# app fits the requirement that it stored for the last one.
this = OUT / "this" / APP.name
this.parent.mkdir()
APP.rename(this)
subprocess.run(["curl", "-sSfLo", OUT / "last.zip", LAST], check=True, timeout=120)
run("ditto", "-x", "-k", OUT / "last.zip", APP.parent)
run("tccutil", "reset", "AudioCapture", "com.amanharshx.shushed")
run("defaults", "delete", "com.amanharshx.shushed")
first_start("the last release")
quit_app("the last release quits")
requirement = run("codesign", "-d", "-r-", APP).split("designated => ")[1]
shutil.rmtree(APP)
this.rename(APP)
if subprocess.run(["codesign", "--verify", f"-R={requirement}", APP]).returncode == 0:
    run("open", APP)
    wait_for("an update that keeps the permission", started)
elif os.environ["GITHUB_REF_TYPE"] == "tag" and "certificate leaf" in requirement:
    fail("with this release, macOS would ask every user again. Only after a stolen key is that right, and then this test has to go")
else:
    first_start("an update that macOS takes for another app")
quit_app("the update quits")

# How fast this Mac is, with the best setting and with the third. It may be too slow for the best one.
for pace in (0, 2):
    self_test(f"pace {pace}", voice, f"--pace={pace}")
# What a user hears from the app itself. First it gets some sound, to find out how much this Mac can do.
run("open", APP)
for mode, state in (("Voices", "Voices only"), ("Main Speaker", "Main speaker only")):
    player = subprocess.Popen(["afplay", OUT / "long.wav"])
    on_screen(f'click menu item "{mode}" of menu "Play" of menu bar item "Play" of menu bar 1')
    wait_for(f"{mode} once more", lambda: state in texts())
    time.sleep(5)
    player.kill()
    found = None
    for attempt in range(12):
        if found := self_test(f"{mode} {attempt + 1}", voice, "--app"):
            break
    print("the window says:", texts())
    if not found or found[0] < 20 or found[1] < -10:
        fail(f"{mode} should take at least 20 dB of the music and at most 10 dB of the voice")
quit_app("quits at the end")
if crashes := list((Path.home() / "Library/Logs/DiagnosticReports").glob("*hushed*")):
    for file in crashes:
        shutil.copy(file, OUT)
    fail(f"it crashed: {[file.name for file in crashes]}")
print("Everything works on this Mac.")
