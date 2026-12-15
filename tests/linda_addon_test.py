# Integration test for the ConcatTTS add-on; run through scripts/test_addon_in_linda.sh.
"""Exercise the ConcatTTS add-on through the installed Linda's own speech stack, in this process only."""
import gettext, json, os, sys, time, wave, zipfile
from array import array
from pathlib import Path

SOURCE, ADDON, WORK = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
# Install the package the way NVDA does: zipfile extraction, which drops file modes.
target = WORK / "installed"
with zipfile.ZipFile(ADDON) as z:
    for info in z.infolist():
        z.extract(info, target)
print("engine executable after extraction:", os.access(target / "synthDrivers/concattts_engine/ctts", os.X_OK))

sys.dont_write_bytecode = True
sys.path.insert(0, str(SOURCE))
from linuxPlatform import bootstrap
bootstrap.install()
gettext.NullTranslations().install(names=["pgettext", "npgettext", "ngettext"])
import globalVars
os.chdir(SOURCE)
globalVars.appDir = str(SOURCE)
globalVars.appPid = os.getpid()
(WORK / "config").mkdir()
globalVars.appArgs.configPath = str(WORK / "config")
import config
config.initialize()

import core, NVDAHelper  # noqa: F401  (core.main's import order)
import characterProcessing, languageHandler, nvwave, queueHandler, speech, speechDictHandler, synthDriverHandler
import synthDrivers
from linuxPlatform.audioOutput import captureSink  # noqa: F401
from speech.commands import CharacterModeCommand, IndexCommand, LangChangeCommand, PitchCommand

synthDrivers.__path__.append(str(target / "synthDrivers"))
kept = []
_writeframes = wave.Wave_write.writeframes
def writeframes(self, data):
    kept.append((time.monotonic(), bytes(data)))
    _writeframes(self, data)
wave.Wave_write.writeframes = writeframes

languageHandler.setLanguage("en")
nvwave.initialize(); speechDictHandler.initialize(); characterProcessing.initialize()
config.conf["speech"]["synth"] = "concattts"
speech.initialize()
synth = synthDriverHandler.getSynth()
print("synth:", synth.name, "|", synth.description)
print("voices:", {k: (v.displayName, v.language) for k, v in synth.availableVoices.items()})
print("settings:", [s.id for s in synth.supportedSettings], "voice:", synth.voice, "rate:", synth.rate)

events = []
class Heard:
    def onIndex(self, synth, index): events.append(("index", index, time.monotonic()))
    def onDone(self, synth): events.append(("done", None, time.monotonic()))
heard = Heard()
synthDriverHandler.synthIndexReached.register(heard.onIndex)
synthDriverHandler.synthDoneSpeaking.register(heard.onDone)

def waitFor(cond, timeout=30):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        queueHandler.pumpAll()
        if cond(): return True
        time.sleep(0.002)
    return False

def say(seq, name):
    start = time.monotonic()
    synth.speak(seq)
    ok = waitFor(lambda: any(e[0] == "done" and e[2] >= start for e in events))
    firstAudio = next((t for t, c in kept if t >= start and any(c)), None)
    samples = array("h")
    for t, c in kept:
        if t >= start: samples.frombytes(c)
    with wave.open(str(WORK / f"{name}.wav"), "wb") as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(16000); w.writeframes(samples.tobytes())
    got = [(k, i) for k, i, t in events if t >= start]
    print(f"{name}: finished={ok} events={got} audio={len(samples)/16000:.2f}s "
          f"first-sound-after={None if firstAudio is None else round(firstAudio-start, 3)}s")
    return got

r = {}
r["indexes"] = say(["Hello world.", IndexCommand(1), "Привет, мир.", IndexCommand(2), "Open the README file, пожалуйста."], "mixed")
synth.voice = "ru"
r["ru"] = say([LangChangeCommand("ru_RU"), "Сегодня хорошая погода.", IndexCommand(5)], "russian")
r["spell"] = say([CharacterModeCommand(True), "в", CharacterModeCommand(False), " ", PitchCommand(1.3), "Ж"], "spell")
# Other voice families, such as test voices: switching loads them without a false "done speaking".
for voiceId in [v for v in synth.availableVoices if v not in ("auto", "en", "ru")]:
    before = len(events)
    synth.voice = voiceId
    assert synth.voice == voiceId, synth.voice
    time.sleep(1.5); queueHandler.pumpAll()
    assert len(events) == before, f"switching to {voiceId} reported {events[before:]}"
    r[voiceId] = say(["The quick brown fox jumps over the lazy dog.", IndexCommand(7), "Привет."], voiceId.replace(":", "_"))
    assert r[voiceId] == [("index", 7), ("done", None)], (voiceId, r[voiceId])
synth.voice = "auto"; synth.rate = 80
r["fast"] = say(["This is a faster sentence read by the automatic voice."], "fast")
synth.rate = 50

# Cancel: start a long utterance, cancel, and check that sound stops and new speech still works.
long = "Navigating the web with a screen reader means listening to a great deal of text. " * 6
start = time.monotonic()
synth.speak([long, IndexCommand(9)])
waitFor(lambda: any(t >= start and any(c) for t, c in kept), 10)
time.sleep(0.3)
cancelAt = time.monotonic()
synth.cancel()
time.sleep(1.0); queueHandler.pumpAll()
after = sum(len(c) for t, c in kept if t > cancelAt + 0.2 and any(c)) / 2 / 16000
print(f"cancel: sound after cancel={after:.2f}s, index 9 reported={any(e[1]==9 for e in events)}")
assert after < 0.1, "speech went on after cancel"
assert not any(e[1] == 9 for e in events), "a cancelled utterance reported its index"
r["afterCancel"] = say(["Still speaking after the cancel."], "afterCancel")

# Through NVDA's speech manager, as the rest of the screen reader speaks.
start = time.monotonic()
speech.speakMessage("Speech manager message.")
print("speakMessage finished:", waitFor(lambda: any(e[0] == "done" and e[2] >= start for e in events)))

assert synth.name == "concattts"
assert r["indexes"] == [["index", 1], ["index", 2], ["done", None]] or r["indexes"] == [("index", 1), ("index", 2), ("done", None)]
for name in ("ru", "spell", "fast", "afterCancel"):
    assert r[name][-1] == ("done", None), (name, r[name])
assert r["ru"][0] == ("index", 5)
engine = synth._engine.process
synthDriverHandler.setSynth(None)
print("engine exited on terminate:", engine.poll() is not None)
assert engine.poll() is not None, "the engine outlived the driver"
json.dump(r, open(WORK / "result.json", "w"))
