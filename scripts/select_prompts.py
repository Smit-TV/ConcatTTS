"""Choose recording prompts from plain-text books so that they cover as many sound pairs as possible.

The method follows the CMU ARCTIC prompt selection (Kominek & Black 2003): split the text into
sentences, keep the easy-to-read ones whose words are all in the pronunciation dictionary, then
add sentences greedily, each time taking the one that brings the most not-yet-covered diphones
(pairs of neighbouring phones) per phone. Diphones already in an existing corpus count as covered.

Usage:
    python select_prompts.py --lexicon cmudict.dict --existing CORPUS/etc/txt.done.data \
        --exclude tests/en_sentences.txt --hours 3 --prefix en_gut BOOK.txt ... > prompts.data
"""
import argparse
import collections
import re
import sys

ABBREV = re.compile(r"\b(Mr|Mrs|Ms|Dr|St|Mt|Jr|Sr|Capt|Col|Gen|Lt|Rev|No|vs|etc|viz)\.$", re.I)
SECONDS_PER_PHONE = 0.085  # measured: 61.5 min for 36,224 phones, less the silence at both ends


def load_lexicon(path):
	lex = {}
	for line in open(path, encoding="utf-8", errors="replace"):
		if line.startswith(";;;") or line.startswith("#"):
			continue
		parts = line.split("#")[0].split()
		if len(parts) < 2:
			continue
		word = re.sub(r"\(\d+\)$", "", parts[0]).lower()
		if word not in lex:
			# Vowels keep stressed / unstressed (1 or 2 → 1, 0 → 0), as the synthesizer does.
			lex[word] = [re.sub(r"[12]$", "1", p.lower()) for p in parts[1:]]
	return lex


def book_text(path):
	text = open(path, encoding="utf-8", errors="replace").read()
	start = re.search(r"\*\*\* ?START OF[^\n]*\n", text)
	end = re.search(r"\*\*\* ?END OF", text)
	if start:
		text = text[start.end() : end.start() if end else None]
	text = text.replace("’", "'").replace("‘", "'").replace("“", " ").replace("”", " ")
	text = text.replace('"', " ").replace("_", "").replace("—", ", ").replace("--", ", ")
	paragraphs = re.split(r"\n\s*\n", text)
	return [" ".join(p.split()) for p in paragraphs]


def sentences(paragraph):
	parts = re.split(r"(?<=[.!?])\s+(?=[A-Z])", paragraph)
	out = []
	for s in parts:
		s = s.strip()
		if not s or ABBREV.search(s):
			continue
		out.append(s)
	return out


def clean(sentence, lex):
	s = sentence.replace(";", ",").replace(":", ",")
	s = re.sub(r"\s*,\s*(,\s*)+", ", ", s).strip(" ,")
	if not re.fullmatch(r"[A-Z][A-Za-z ,'\-]*[a-z][.!?]", s):
		return None
	if re.search(r"\b[A-Z]{2,}\b", s) or "''" in s or " '" in s or "' " in s:
		return None
	words = [w.strip("'-").lower() for w in re.findall(r"[A-Za-z'\-]+", s)]
	if not 6 <= len(words) <= 18:
		return None
	phones = []
	for w in words:
		for part in w.split("-"):
			if part not in lex:
				return None
			phones.extend(lex[part])
	return s, phones


def diphones(phones):
	seq = ["pau"] + phones + ["pau"]
	return [a + "-" + b for a, b in zip(seq, seq[1:])]


def main():
	ap = argparse.ArgumentParser()
	ap.add_argument("--lexicon", required=True)
	ap.add_argument("--existing", help="txt.done.data of the corpus that is already recorded")
	ap.add_argument("--exclude", help="text file whose sentences must not be chosen (test sentences)")
	ap.add_argument("--hours", type=float, default=3.0)
	ap.add_argument("--prefix", default="en_gut")
	ap.add_argument("books", nargs="+")
	a = ap.parse_args()

	lex = load_lexicon(a.lexicon)
	exclude = set()
	if a.exclude:
		exclude = {" ".join(l.lower().split()) for l in open(a.exclude, encoding="utf-8")}

	have = collections.Counter()
	if a.existing:
		for line in open(a.existing, encoding="utf-8"):
			m = re.match(r'\s*\(\s*\S+\s+"(.*)"\s*\)', line)
			if m:
				ph = []
				for w in re.findall(r"[A-Za-z']+", m.group(1)):
					ph.extend(lex.get(w.strip("'").lower(), []))
				have.update(diphones(ph))
	before = len(have)

	seen, pool = set(), []
	for book in a.books:
		for para in book_text(book):
			for s in sentences(para):
				c = clean(s, lex)
				if not c:
					continue
				key = " ".join(c[0].lower().split())
				if key in seen or key in exclude:
					continue
				seen.add(key)
				pool.append((c[0], c[1], diphones(c[1])))
	print(f"{len(pool)} usable sentences from {len(a.books)} books", file=sys.stderr)

	# Lazy greedy selection: a sentence's gain can only fall as coverage grows.
	def gain(item):
		return sum(1.0 / (1 + have[d]) ** 2 for d in set(item[2])) / len(item[1])

	import heapq

	heap = [(-gain(it), i) for i, it in enumerate(pool)]
	heapq.heapify(heap)
	chosen, seconds, budget = [], 0.0, a.hours * 3600
	while heap and seconds < budget:
		g, i = heapq.heappop(heap)
		g2 = gain(pool[i])
		if heap and g2 < -heap[0][0] - 1e-12:
			heapq.heappush(heap, (-g2, i))
			continue
		chosen.append(pool[i])
		have.update(pool[i][2])
		seconds += len(pool[i][1]) * SECONDS_PER_PHONE + 0.6

	for n, (text, _, _) in enumerate(chosen, 1):
		print(f'( {a.prefix}_{n:04d} "{text}" )')
	print(
		f"chose {len(chosen)} sentences, about {seconds / 3600:.2f} h; "
		f"distinct diphones {before} -> {len(have)}",
		file=sys.stderr,
	)


if __name__ == "__main__":
	main()
