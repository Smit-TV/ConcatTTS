#!/usr/bin/env python3
"""Make ru_accents.txt, the engine's second Russian stress dictionary, from Koziev's
all_accents.tsv (CC0; https://github.com/Koziev/NLP_Datasets, Stress/all_accents.zip).

Keeps words of two or more syllables that the main dictionary (msu_ru_nsh_dict.scm) lacks.
Output lines, sorted by UTF-8 bytes: word<TAB>stressed vowel (1-based)[<TAB>spelling with ё].

usage: make_ru_accents.py all_accents.tsv msu_ru_nsh_dict.scm out.txt
"""
import re
import sys

VOWELS = set("аеёиоуыэюя")


def main():
	accents, main_dict, out = sys.argv[1:4]
	known = set()
	for line in open(main_dict, encoding="utf-8"):
		m = re.match(r'\("([^"]+)"', line.strip())
		if m:
			known.add(m.group(1).lower())
			known.add(m.group(1).lower().replace("ё", "е"))
	entries = {}
	for line in open(accents, encoding="utf-8"):
		parts = line.rstrip("\n").split("\t")
		if len(parts) != 2:
			continue
		word, marked = parts[0].lower(), parts[1].lower()
		if not re.fullmatch(r"[а-яё]+", word) or word in known:
			continue
		if sum(c in VOWELS for c in word) < 2:
			continue
		# ^ precedes the stressed vowel; ё is always stressed.
		if "^" in marked:
			before = marked[: marked.index("^")]
			n = sum(c in VOWELS for c in before) + 1
		elif "ё" in word:
			n = sum(c in VOWELS for c in word[: word.index("ё")]) + 1
		else:
			continue
		if n > sum(c in VOWELS for c in word):
			continue
		plain = word.replace("ё", "е")
		value = f"{n}\t{word}" if word != plain else f"{n}"
		entries.setdefault(plain, value)
	with open(out, "w", encoding="utf-8") as f:
		for k in sorted(entries, key=lambda s: s.encode("utf-8")):
			f.write(f"{k}\t{entries[k]}\n")
	print(f"{len(entries)} words written to {out}")


if __name__ == "__main__":
	main()
