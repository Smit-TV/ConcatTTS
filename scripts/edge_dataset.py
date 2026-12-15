"""Generate a test corpus from an Edge TTS voice, for private quality testing only.

Reads the prompts of an existing corpus (etc/txt.done.data) and writes, in the same Festvox layout:
    OUT/etc/txt.done.data   the prompts, as given (Russian keeps its "+" stress marks)
    OUT/wav/<id>.wav        16 kHz mono
    OUT/words/<id>.txt      "start end word" per line, seconds, from the service's word boundaries
Requests go one at a time with a pause between them; a failure is retried with back-off, and the run
stops after repeated failures. Utterances already written are skipped, so a run can be resumed.

Delete the result with:  rm -rf data/raw/edge-*

Usage: python edge_dataset.py VOICE PROMPTS_TXT OUT_DIR [--limit N]
"""

import argparse
import asyncio
import os
import re
import subprocess
import sys
import time

import edge_tts

PAUSE = 0.6  # seconds between requests
MAX_FAILURES = 5


def read_prompts(path):
	prompts = []
	for line in open(path, encoding="utf-8"):
		m = re.match(r'\s*\(\s*(\S+)\s+"(.*)"\s*\)\s*$', line)
		if m:
			prompts.append((m.group(1), m.group(2)))
	return prompts


async def synth(voice, text, mp3_path):
	words = []
	c = edge_tts.Communicate(text, voice, boundary="WordBoundary")
	with open(mp3_path, "wb") as f:
		async for ch in c.stream():
			if ch["type"] == "audio":
				f.write(ch["data"])
			elif ch["type"] == "WordBoundary":
				start = ch["offset"] / 1e7
				words.append((start, start + ch["duration"] / 1e7, ch["text"]))
	return words


def main():
	ap = argparse.ArgumentParser()
	ap.add_argument("voice")
	ap.add_argument("prompts")
	ap.add_argument("out")
	ap.add_argument("--limit", type=int)
	ap.add_argument("--rate", type=int, default=24000, help="WAV sample rate (Edge TTS sends 24 kHz)")
	ap.add_argument(
		"--sentence-breaks",
		action="store_true",
		help="pause between sentences (for letter recordings that are cut at the pause)",
	)
	a = ap.parse_args()
	prompts = read_prompts(a.prompts)[: a.limit]
	for d in ("etc", "wav", "words", "mp3"):
		os.makedirs(os.path.join(a.out, d), exist_ok=True)
	with open(os.path.join(a.out, "etc", "txt.done.data"), "w", encoding="utf-8") as f:
		for uid, text in prompts:
			f.write(f'( {uid} "{text}" )\n')
	failures = 0
	done = 0
	for i, (uid, text) in enumerate(prompts):
		wav = os.path.join(a.out, "wav", uid + ".wav")
		words_path = os.path.join(a.out, "words", uid + ".txt")
		if os.path.exists(wav) and os.path.exists(words_path):
			continue
		spoken = text.replace("+", "")
		if a.sentence_breaks:
			# A blank line makes Edge pause ~0.4 s between sentences (". " alone barely pauses).
			spoken = spoken.replace(". ", ".\n\n")
		mp3 = os.path.join(a.out, "mp3", uid + ".mp3")
		while True:
			try:
				words = asyncio.run(synth(a.voice, spoken, mp3))
				if not words or os.path.getsize(mp3) == 0:
					raise RuntimeError("no audio or no word boundaries")
				break
			except Exception as e:  # noqa: BLE001
				failures += 1
				print(f"{uid}: {e!r} (failure {failures})", file=sys.stderr, flush=True)
				if failures >= MAX_FAILURES:
					sys.exit("too many failures; stopping (resume later with the same command)")
				time.sleep(10 * failures)
		failures = 0
		subprocess.run(
			["ffmpeg", "-loglevel", "error", "-y", "-i", mp3, "-ac", "1", "-ar", str(a.rate), "-sample_fmt", "s16", wav],
			check=True,
		)
		with open(words_path, "w", encoding="utf-8") as f:
			for s, e, w in words:
				f.write(f"{s:.4f} {e:.4f} {w}\n")
		done += 1
		if done % 50 == 0:
			print(f"{i + 1}/{len(prompts)}", flush=True)
		time.sleep(PAUSE)
	print(f"finished: {len(prompts)} prompts in {a.out}", flush=True)


if __name__ == "__main__":
	main()
