# ConcatTTS synthesizer driver for Linda (NVDA on Linux).

"""ConcatTTS, a unit-selection synthesizer for English and Russian, as an NVDA synthesizer.

The engine runs as a child process, ``ctts serve``, kept beside this module in concattts_engine/
with its voices. The voices stay loaded in it, so each utterance costs only the synthesis, a few
milliseconds. Running it apart from the screen reader also means that a failure in the engine cannot
take the screen reader with it: the process is started again on the next utterance.

The protocol is documented in the engine's src/server.rs: one request line per utterance, and the
reply is a header line followed by 16-bit mono PCM.

An NVDA speech sequence is cut at every index mark and every change of voice, rate, pitch, volume or
character mode. Each piece is synthesized and fed to the player, and the index after it is fed as an
empty chunk whose completion reports the mark, as eSpeak's driver does. A worker thread does the
synthesis and the feeding, so speak() returns at once, and cancel() moves the generation on so that
the worker drops whatever belongs to the speech it cancelled.

The "Automatic" voice reads Latin text with the English voice and Cyrillic text with the Russian
one, inside a single utterance, so mixed text needs no language marks.
"""

import os
import re
import queue
import subprocess
import threading
from collections import OrderedDict
from dataclasses import dataclass

import config
import languageHandler
import nvwave
from logHandler import log
from speech.commands import (
	BreakCommand,
	CharacterModeCommand,
	IndexCommand,
	LangChangeCommand,
	PitchCommand,
	RateCommand,
	VolumeCommand,
)
from speech.types import SpeechSequence
from synthDriverHandler import SynthDriver as BaseSynthDriver
from synthDriverHandler import VoiceInfo, synthDoneSpeaking, synthIndexReached

try:
	import addonHandler

	addonHandler.initTranslation()
except Exception:  # Loaded outside an add-on, as in tests.

	def _(s):
		return s


ENGINE_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "concattts_engine")
#: The engine is looked for here first, so that a development build can be used without repackaging.
ENGINE_DIR_VARIABLE = "CONCATTTS_ENGINE_DIR"
#: The rate the engine is asked to produce, and the player plays: Edge TTS voices are recorded at
#: 24 kHz, and 16 kHz voices are resampled to it.
SAMPLE_RATE = 24000
BYTES_PER_SAMPLE = 2
#: Audio is given to the player 50 ms at a time.
FEED_BYTES = SAMPLE_RATE * BYTES_PER_SAMPLE // 20
#: How long the engine may take to start and load a voice, and to answer one request.
LOAD_TIMEOUT = 30.0
#: Variables that would make the engine, a static program, no different, but which are cleared as
#: Linda clears them for every program it starts, so that nothing of Linda's Nix closure leaks into it.
ENVIRONMENT_CLEARED = ("LD_LIBRARY_PATH", "LD_PRELOAD", "LD_AUDIT", "PYTHONPATH", "PYTHONHOME")

LANGS = ("en", "ru")
DEFAULT_FAMILY = "default"


def engineDir() -> str:
	return os.environ.get(ENGINE_DIR_VARIABLE) or ENGINE_DIR


@dataclass(frozen=True)
class VoiceDir:
	"""A voice built by ``ctts build``: a directory of the engine's voices directory."""

	id: str
	lang: str
	family: str
	name: str


def installedVoices(directory: str | None = None) -> list[VoiceDir]:
	"""The voices in the engine's voices directory, sorted by id, as the engine finds them."""
	root = os.path.join(directory or engineDir(), "voices")
	found = []
	try:
		entries = sorted(os.listdir(root))
	except OSError:
		return []

	def read(path: str) -> str:
		try:
			with open(path, encoding="utf-8") as f:
				return f.read().strip()
		except OSError:
			return ""

	for entry in entries:
		path = os.path.join(root, entry)
		lang = read(os.path.join(path, "lang"))
		if lang not in LANGS or not os.path.isfile(os.path.join(path, "voice.bin")):
			continue
		family = read(os.path.join(path, "family")) or DEFAULT_FAMILY
		found.append(VoiceDir(entry, lang, family, read(os.path.join(path, "name")) or entry))
	return found


def autoVoiceId(family: str) -> str:
	"""The id of a family's automatic voice; plain "auto" for the default family, as in earlier versions."""
	return "auto" if family == DEFAULT_FAMILY else f"auto:{family}"


def ensureExecutable(path: str) -> bool:
	"""Make the engine executable if it is not. NVDA installs an add-on by extracting its zip file, which
	keeps no file modes, so the engine arrives without its executable bit."""
	if not os.path.isfile(path):
		return False
	if not os.access(path, os.X_OK):
		try:
			os.chmod(path, os.stat(path).st_mode | 0o755)
		except OSError:
			log.error(f"ConcatTTS: cannot make {path} executable", exc_info=True)
			return False
	return True


def rateFactor(rate: int) -> float:
	"""NVDA's rate, 0 to 100, as a tempo: half speed at 0, natural at 50, three and a half times at 100."""
	if rate < 50:
		return 2 ** ((rate - 50) / 50)
	return 3.5 ** ((rate - 50) / 50)


def pitchFactor(pitch: int) -> float:
	"""NVDA's pitch, 0 to 100, as a factor: half an octave down at 0, natural at 50, half an octave up at 100."""
	return 2 ** ((pitch - 50) / 100)


def langOf(code: str | None) -> str | None:
	"""The engine language for an NVDA language code such as ``ru_RU`` or ``en-GB``, if there is one."""
	primary = (code or "").replace("-", "_").split("_")[0].lower()
	return primary if primary in LANGS else None


#: Silence added between the pieces of split text, on top of the ~100 ms the engine ends each with.
SENTENCE_GAP_MS = 300
#: Text shorter than this is not split: synthesis of a short sentence takes a few milliseconds.
SPLIT_MIN_CHARS = 60
#: Words after which a full stop does not end a sentence.
ABBREVIATIONS = frozenset(
	"mr mrs ms dr st jr sr vs etc eg ie no fig vol prof inc ltd co т г гг см стр им др тыс млн руб".split()
)
_SENTENCE_END = re.compile(r"(?<=[.!?…;:])\s+|\n+")


def splitSentences(text: str) -> list[str]:
	"""Split text at sentence ends into pieces of at least SPLIT_MIN_CHARS characters (the last may
	be shorter), not after abbreviations or single letters."""
	if len(text) < SPLIT_MIN_CHARS:
		return [text] if text else []
	pieces: list[str] = []
	current = ""
	start = 0
	for m in _SENTENCE_END.finditer(text):
		part = text[start : m.start()]
		start = m.end()
		current += part
		lastWord = re.split(r"\W+", current.rstrip(".!?…;: ").lower())[-1] if current.strip() else ""
		if current.endswith(".") and (lastWord in ABBREVIATIONS or len(lastWord) == 1):
			current += " "
			continue
		if len(current.strip()) >= SPLIT_MIN_CHARS:
			pieces.append(current.strip())
			current = ""
		else:
			current += m.group(0) if "\n" not in m.group(0) else " "
	current += text[start:]
	if current.strip():
		if pieces and len(current.strip()) < 15:
			pieces[-1] += " " + current.strip()
		else:
			pieces.append(current.strip())
	return pieces


def cleanText(text: str) -> str:
	"""Text as one line of the protocol: line breaks and tabs become spaces, control characters go."""
	return "".join(" " if ch in "\t\r\n\v\f" else ch for ch in text if ch >= " " or ch in "\t\r\n\v\f")


class EngineError(RuntimeError):
	pass


class Engine:
	"""The ``ctts serve`` process. Only one thread talks to it at a time."""

	def __init__(self, directory: str):
		self.directory = directory
		self.process: subprocess.Popen | None = None
		self.voices: list[str] = []
		self._nextId = 0
		self._lock = threading.Lock()

	@property
	def binary(self) -> str:
		return os.path.join(self.directory, "ctts")

	def start(self, preload: list[str]):
		if not ensureExecutable(self.binary):
			raise EngineError(f"no engine at {self.binary}")
		env = {k: v for k, v in os.environ.items() if k not in ENVIRONMENT_CLEARED}
		self.process = subprocess.Popen(
			[
				self.binary,
				"serve",
				"--voices",
				os.path.join(self.directory, "voices"),
				"--rate",
				str(SAMPLE_RATE),
			],
			stdin=subprocess.PIPE,
			stdout=subprocess.PIPE,
			stderr=subprocess.DEVNULL,
			env=env,
			# Its own session, so that a signal to Linda's process group does not reach it.
			start_new_session=True,
		)
		ready = self._readLine()
		if not ready.startswith("READY "):
			raise EngineError(f"engine did not start: {ready!r}")
		self.voices = [voice for voice in ready[6:].split(",") if voice]
		for voice in preload:
			self._load(voice)
		log.info(f"ConcatTTS engine started with voices {', '.join(self.voices)}")

	def _load(self, voice: str):
		if voice not in self.voices:
			return
		self._send(f"LOAD {voice}")
		reply = self._readLine()
		if not reply.startswith("LOADED "):
			raise EngineError(f"engine could not load the voice {voice}: {reply}")

	def load(self, voices: list[str]):
		"""Load voices ahead of their first use, so that it is not delayed."""
		with self._lock:
			if not self.alive():
				self.start(preload=[])
			for voice in voices:
				self._load(voice)

	def _send(self, line: str):
		assert self.process and self.process.stdin
		self.process.stdin.write(line.encode("utf-8") + b"\n")
		self.process.stdin.flush()

	def _readLine(self) -> str:
		assert self.process and self.process.stdout
		raw = self.process.stdout.readline()
		if not raw:
			raise EngineError("the engine exited")
		return raw.decode("utf-8", "replace").rstrip("\n")

	def _readExactly(self, size: int) -> bytes:
		assert self.process and self.process.stdout
		data = self.process.stdout.read(size)
		if len(data) != size:
			raise EngineError("the engine exited while sending audio")
		return data

	def alive(self) -> bool:
		return self.process is not None and self.process.poll() is None

	def speak(self, voice: str, rate: float, pitch: float, volume: float, spell: bool, text: str) -> bytes:
		"""Synthesize one utterance and return its audio, starting the engine again if it has died."""
		with self._lock:
			if not self.alive():
				log.warning("ConcatTTS engine is not running; starting it again")
				self.start(preload=[])
			self._nextId += 1
			requestId = str(self._nextId)
			self._send(
				f"SPEAK {requestId} {voice} {rate:.3f} {pitch:.3f} {volume:.3f} {int(spell)}\t{cleanText(text)}",
			)
			header = self._readLine()
			kind, _sep, rest = header.partition(" ")
			if kind == "ERROR":
				raise EngineError(rest)
			if kind != "AUDIO":
				raise EngineError(f"unexpected reply {header!r}")
			replyId, size = rest.split()
			audio = self._readExactly(int(size))
			done = self._readLine()
			if replyId != requestId or done != f"DONE {requestId}":
				raise EngineError(f"reply out of step: {header!r}, {done!r}")
			return audio

	def stop(self):
		process, self.process = self.process, None
		if not process:
			return
		try:
			if process.stdin:
				process.stdin.write(b"QUIT\n")
				process.stdin.close()
			process.wait(timeout=2)
		except (OSError, subprocess.TimeoutExpired, ValueError):
			process.kill()
			process.wait()


class SynthDriver(BaseSynthDriver):
	name = "concattts"
	# Translators: The name of the synthesizer in the synthesizer list.
	description = _("ConcatTTS (English and Russian)")

	supportedSettings = (
		BaseSynthDriver.VoiceSetting(),
		BaseSynthDriver.RateSetting(),
		BaseSynthDriver.PitchSetting(),
		BaseSynthDriver.VolumeSetting(),
	)
	supportedCommands = {  # noqa: RUF012
		IndexCommand,
		CharacterModeCommand,
		LangChangeCommand,
		BreakCommand,
		PitchCommand,
		RateCommand,
		VolumeCommand,
	}
	supportedNotifications = {synthIndexReached, synthDoneSpeaking}  # noqa: RUF012

	@classmethod
	def check(cls) -> bool:
		directory = engineDir()
		return ensureExecutable(os.path.join(directory, "ctts")) and bool(installedVoices(directory))

	def __init__(self):
		super().__init__()
		self._engine = Engine(engineDir())
		self._voiceDirs = {v.id: v for v in installedVoices()}
		families = {v.family for v in self._voiceDirs.values()}
		first = DEFAULT_FAMILY if DEFAULT_FAMILY in families else min(families)
		self._engine.start(preload=[v.id for v in self._voiceDirs.values() if v.family == first])
		self._uiLang = langOf(languageHandler.getLanguage()) or "en"
		self._voice = next(iter(self._getAvailableVoices()))
		self._rate = 50
		self._pitch = 50
		self._volume = 100
		self._player = nvwave.WavePlayer(
			channels=1,
			samplesPerSec=SAMPLE_RATE,
			bitsPerSample=BYTES_PER_SAMPLE * 8,
			outputDevice=config.conf["audio"]["outputDevice"],
		)
		self._generation = 0
		self._queue: queue.Queue = queue.Queue()
		self._worker = threading.Thread(target=self._run, name="ConcatTTS synthesis", daemon=True)
		self._worker.start()

	def terminate(self):
		self.cancel()
		self._queue.put(None)
		self._worker.join(timeout=5)
		self._engine.stop()
		self._player.close()
		super().terminate()

	# Settings.

	def _getAvailableVoices(self) -> OrderedDict[str, VoiceInfo]:
		voices: OrderedDict[str, VoiceInfo] = OrderedDict()
		dirs = list(self._voiceDirs.values())
		families = sorted({v.family for v in dirs}, key=lambda f: (f != DEFAULT_FAMILY, f))
		for family in families:
			if len({v.lang for v in dirs if v.family == family}) > 1:
				voiceId = autoVoiceId(family)
				if family == DEFAULT_FAMILY:
					# Translators: The voice that picks English or Russian by the alphabet of the text.
					label = _("Automatic, English and Russian")
				else:
					# Translators: A family's voice that picks English or Russian by the alphabet of the text.
					label = _("Automatic, {family} (English and Russian)").format(family=family.title())
				voices[voiceId] = VoiceInfo(voiceId, label, self._uiLang)
		for family in families:
			for v in dirs:
				if v.family == family:
					voices[v.id] = VoiceInfo(v.id, v.name, {"en": "en_US", "ru": "ru_RU"}[v.lang])
		return voices

	def _get_voice(self) -> str:
		return self._voice

	def _set_voice(self, value: str):
		if value not in self.availableVoices or value == self._voice:
			return
		self._voice = value
		family = self._family(value)
		self._queue.put((self._generation, [("load", [v.id for v in self._voiceDirs.values() if v.family == family])]))

	def _family(self, voiceId: str) -> str:
		if voiceId in self._voiceDirs:
			return self._voiceDirs[voiceId].family
		return voiceId.partition(":")[2] or DEFAULT_FAMILY

	def _get_language(self) -> str | None:
		return self.availableVoices[self._voice].language

	def _get_rate(self) -> int:
		return self._rate

	def _set_rate(self, value: int):
		self._rate = max(0, min(100, int(value)))

	def _get_pitch(self) -> int:
		return self._pitch

	def _set_pitch(self, value: int):
		self._pitch = max(0, min(100, int(value)))

	def _get_volume(self) -> int:
		return self._volume

	def _set_volume(self, value: int):
		self._volume = max(0, min(100, int(value)))

	# Speech.

	def _engineVoice(self, langOverride: str | None) -> str:
		"""The engine's voice argument for text under the given language command, if any."""
		if self._voice not in self._voiceDirs:
			return f"auto:{langOverride or self._uiLang}:{self._family(self._voice)}"
		current = self._voiceDirs[self._voice]
		if langOverride and langOverride != current.lang:
			# The same family's voice for that language, or else any voice for it.
			others = [v for v in self._voiceDirs.values() if v.lang == langOverride]
			same = [v for v in others if v.family == current.family]
			if same or others:
				return (same or others)[0].id
		return current.id

	def _plan(self, speechSequence: SpeechSequence) -> list[tuple]:
		"""Turn a speech sequence into the worker's steps: ("text", request arguments), ("break", ms)
		and ("index", index)."""
		steps: list[tuple] = []
		text: list[str] = []
		lang: str | None = None
		rateMul = pitchMul = volumeMul = 1.0
		spell = False

		def flush():
			joined = "".join(text).strip()
			text.clear()
			# Sentence by sentence, so that the first one plays while the rest is synthesized.
			for n, chunk in enumerate([joined] if spell else splitSentences(joined)):
				if n:
					# The engine ends a piece with a short pause; make it a sentence pause.
					steps.append(("break", int(SENTENCE_GAP_MS / max(1.0, rateFactor(self._rate) * rateMul))))
				steps.append(
					(
						"text",
						(
							self._engineVoice(lang),
							rateFactor(self._rate) * rateMul,
							pitchFactor(self._pitch) * pitchMul,
							min(1.0, self._volume / 100 * volumeMul),
							spell,
							chunk,
						),
					),
				)

		for item in speechSequence:
			if isinstance(item, str):
				text.append(item)
				continue
			flush()
			if isinstance(item, IndexCommand):
				steps.append(("index", item.index))
			elif isinstance(item, BreakCommand):
				steps.append(("break", item.time))
			elif isinstance(item, CharacterModeCommand):
				spell = item.state
			elif isinstance(item, LangChangeCommand):
				lang = langOf(item.lang)
			elif isinstance(item, RateCommand):
				rateMul = item.multiplier
			elif isinstance(item, PitchCommand):
				pitchMul = item.multiplier
			elif isinstance(item, VolumeCommand):
				volumeMul = item.multiplier
			else:
				log.debugWarning(f"ConcatTTS: unsupported speech command {item!r}")
		flush()
		return steps

	def speak(self, speechSequence: SpeechSequence):
		self._queue.put((self._generation, self._plan(speechSequence)))

	def cancel(self):
		self._generation += 1
		try:
			while True:
				job = self._queue.get_nowait()
				if job is None:
					# Termination must still happen.
					self._queue.put(None)
					break
		except queue.Empty:
			pass
		self._player.stop()

	def pause(self, switch: bool):
		self._player.pause(switch)

	def _current(self, generation: int) -> bool:
		return generation == self._generation

	def _feed(self, generation: int, data: bytes, onDone=None):
		"""Feed audio unless its speech was cancelled; stop the player again if a cancel came during the
		feed, since a player fed after stop() plays what it was fed."""
		if not self._current(generation):
			return
		self._player.feed(data, onDone=onDone)
		if not self._current(generation):
			self._player.stop()

	def _run(self):
		while True:
			job = self._queue.get()
			if job is None:
				break
			generation, steps = job
			try:
				self._speakSteps(generation, steps)
			except Exception:
				log.error("ConcatTTS: speaking failed", exc_info=True)

	def _speakSteps(self, generation: int, steps: list[tuple]):
		for kind, value in steps:
			if not self._current(generation):
				return
			if kind == "text":
				try:
					audio = self._engine.speak(*value)
				except EngineError as error:
					log.error(f"ConcatTTS: {error}")
					continue
				except OSError:
					log.error("ConcatTTS: lost the engine", exc_info=True)
					self._engine.stop()
					continue
				# In short pieces, as eSpeak's callback feeds, so that playback starts with the first piece
				# and a cancel takes effect between pieces.
				for offset in range(0, len(audio), FEED_BYTES):
					if not self._current(generation):
						return
					self._feed(generation, audio[offset : offset + FEED_BYTES])
			elif kind == "load":
				try:
					self._engine.load(value)
				except (EngineError, OSError):
					log.error("ConcatTTS: could not load voices", exc_info=True)
			elif kind == "break":
				samples = SAMPLE_RATE * int(value) // 1000
				self._feed(generation, bytes(samples * BYTES_PER_SAMPLE))
			elif kind == "index":
				self._feed(
					generation,
					b"",
					onDone=lambda index=value: synthIndexReached.notify(synth=self, index=index),
				)
		if not self._current(generation) or all(kind == "load" for kind, _value in steps):
			# Nothing was spoken (a job that only loads voices), so nothing is done speaking.
			return
		self._player.idle()
		if self._current(generation):
			synthDoneSpeaking.notify(synth=self)
