#!/usr/bin/env bash
# Download the free corpora and build both voices.
#   English: CMU ARCTIC "slt" (US female), CMU licence (free, commercial use OK)
#   Russian: msu_ru_nsh (male), Nickolay V. Shmyrev, MIT-style licence
#   Lexicon: CMUdict (BSD-2-Clause); the Russian lexicon ships with its corpus.
set -euo pipefail
cd "$(dirname "$0")/.."
RAW=data/raw
mkdir -p "$RAW/en" "$RAW/ru" "$RAW/lex"

fetch() { # url dest
  [ -s "$2" ] && { echo "have $2"; return; }
  echo "downloading $1"
  curl -fL --retry 3 -o "$2.part" "$1" && mv "$2.part" "$2"
}

fetch http://festvox.org/cmu_arctic/cmu_arctic/packed/cmu_us_slt_arctic-0.95-release.tar.bz2 "$RAW/en/slt.tar.bz2"
fetch https://deb.debian.org/debian/pool/main/f/festvox-ru/festvox-ru_0.5+dfsg.orig.tar.bz2 "$RAW/ru/festvox-ru.tar.bz2"
fetch https://raw.githubusercontent.com/cmusphinx/cmudict/master/cmudict.dict "$RAW/lex/cmudict.dict"
fetch https://raw.githubusercontent.com/cmusphinx/cmudict/master/LICENSE "$RAW/lex/LICENSE.cmudict"

[ -d "$RAW/en/cmu_us_slt_arctic" ] || tar -C "$RAW/en" -xjf "$RAW/en/slt.tar.bz2"
[ -d "$RAW/ru/msu_ru_nsh_clunits" ] || tar -C "$RAW/ru" -xjf "$RAW/ru/festvox-ru.tar.bz2"

cargo build --release
BIN=target/release/concat_tts
$BIN build --lang en --corpus "$RAW/en/cmu_us_slt_arctic" --lexicon "$RAW/lex/cmudict.dict" --out voices/en
$BIN build --lang ru --corpus "$RAW/ru/msu_ru_nsh_clunits" \
  --lexicon "$RAW/ru/msu_ru_nsh_clunits/dict/msu_ru_nsh_dict.scm" --out voices/ru
cp "$RAW/en/cmu_us_slt_arctic/COPYING" voices/en/COPYING
cp "$RAW/ru/msu_ru_nsh_clunits/COPYING" voices/ru/COPYING
cp "$RAW/lex/LICENSE.cmudict" voices/en/LICENSE.cmudict
echo "voices ready in voices/en and voices/ru"
