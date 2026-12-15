# ConcatTTS

A concatenative (unit-selection) text-to-speech synthesizer for **English** and
**Russian**, written in Rust. Voices are built from free, openly licensed
speech corpora.

```
$ ctts say -v voices/en -t "Hello world! This is a concatenative speech synthesizer." -o hello.wav
$ ctts say -v voices/ru -t "Привет, мир! Это синтезатор речи." -o privet.wav
```

## Quick start

```sh
./scripts/fetch_and_build.sh        # downloads ~300 MB, builds voices/en and voices/ru
cargo build --release
B=target/release/concat_tts

$B say -v voices/en -t "The quick brown fox jumps over the lazy dog." -o fox.wav
$B say -v voices/ru -t "Сегодня хорошая погода." -o pogoda.wav
echo "Read from stdin" | $B say -v voices/en -o - | aplay     # stream to a player
$B say -v voices/en --lines -o out < sentences.txt           # out_0001.wav, out_0002.wav, ...
$B say -v voices/ru -t "Тест" --rate 1.2                      # 20% faster (WSOLA)
$B say -v voices/en -t "..." --verbose                        # show which corpus units were chosen
$B phones -v voices/ru -t "з+амок и зам+ок"                   # inspect the front end
```

In Russian text you can force stress with `+` before the vowel (`зам+ок`)
or with a combining acute accent (`замо́к`).

## Screen reader add-on for Linda (NVDA on Linux)

[Linda](https://github.com/Mudb0y/linda) is NVDA ported to Linux. `addon/` is a
synthesizer add-on for it. It uses NVDA's add-on interface and its manifest
says `platforms = linux`.

```sh
rustup target add x86_64-unknown-linux-musl   # once
./scripts/build_addon.sh                       # → dist/concatTTS-0.1.0.nvda-addon (~250 MB)
./scripts/test_addon_in_linda.sh               # optional: test against the installed Linda
```

To install, open Linda's add-on store, choose *Install from external source*,
pick the `.nvda-addon` file and restart Linda. Then choose **ConcatTTS** in
Speech settings (`Linda+Ctrl+S`).

* **Voices:** *Automatic*, which reads Latin text with the English voice and
  Cyrillic text with the Russian voice within one utterance, so mixed text such
  as "Открой README.md" needs no language switching. Also *English, slt* and
  *Russian, nsh*.
* **Settings:** rate (0.5× to 3.5×, by WSOLA), pitch, volume.
* **Supported speech commands:** index marks (say-all, cursor tracking),
  language changes, breaks, character mode (letters are read by name: "вэ",
  "double-u"), and NVDA's pitch, rate and volume changes, for example higher
  pitch for capitals.

How it works:
* The driver (`addon/synthDrivers/concattts.py`) starts `ctts serve` once, a
  statically linked engine, so it runs regardless of the libraries in Linda's
  Nix environment.
* Requests and audio go over a pipe (protocol in `src/server.rs`). The voices
  stay loaded, and each utterance takes 1–7 ms to synthesize.
* A worker thread feeds Linda's player in 50 ms pieces. The first sound comes
  4–27 ms after `speak()`, and cancelling silences speech at once.
* If the engine dies, it is restarted on the next utterance, and the screen
  reader keeps running.

## Data

| Voice | Corpus | Speaker | Size | Licence |
|---|---|---|---|---|
| `en` | [CMU ARCTIC](http://festvox.org/cmu_arctic/) `slt` | US female | 1132 utt., 57 min | CMU, free incl. commercial |
| `ru` | [msu_ru_nsh](https://tracker.debian.org/festvox-ru) (festvox-ru 0.5) | male | 620 utt., 100 min | MIT-style (N. V. Shmyrev) |
| lexicon | [CMUdict](https://github.com/cmusphinx/cmudict) | – | 135k words | BSD-2-Clause |
| lexicon | msu_ru_nsh dictionary + stress tree | – | 181k words | as the corpus |

Both corpora come with phone-level labels (`lab/*.lab`), so no forced
aligner is needed. The corpus licences ask that their copyright notices
be kept; `fetch_and_build.sh` copies them into each voice directory.

## How it works

```
text ─► tokenize ─► normalize ─► lexicon / letter-to-sound ─► phones + stress + positions
                                                                     │
         WAV ◄── overlap-add joins ◄── Viterbi unit selection ◄── half-phone targets
```

**Front ends** (`src/en.rs`, `src/ru.rs`)
* Numbers, ordinals, years, money, percentages, abbreviations (`Dr.`, `Mr.`),
  acronyms spelled out (`FBI`, `ВВП`), foreign script transliterated.
* English: CMUdict lookup and a rule set for unknown words (`src/lts.rs` runs Festival-style
  `LC [ letters ] RC = phones` rules).
* Russian: dictionary stress, a port of the voice's CART stress tree for unknown words
  (`src/cart.rs`), the original letter-to-sound rules, vowel reduction (akanye/ikanye) and
  voicing assimilation and final devoicing. The rules match how the corpus was labelled.
  On the corpus transcripts the predicted phones agree with the corpus labels on
  **99.2%** (ru) and **98.2%** (en) of phones.

**Voice building** (`src/voice.rs`)
* Every labelled phone is cut at its midpoint into two half-phone units.
* The front end's prediction for each transcript is aligned to the labels
  (edit distance) to give the recorded phones stress, word-position and
  phrase-final features.
* At each unit edge MFCCs, F0 (autocorrelation) and energy are stored for the join cost.
* Everything (units and 16-bit audio) is written to `voice.bin`.

**Synthesis** (`src/synth.rs`)
* Target cost: phonetic context on both sides, stress, word position,
  phrase-final position, a penalty for duration outliers, and a cost for
  substituting a missing phone.
* Join cost: zero for units that were adjacent in the recording; otherwise
  MFCC distance, F0 and voicing mismatch, and energy, with an extra
  penalty for joining at phone boundaries instead of mid-phone.
* Candidates are pre-selected (beam of 50 plus the natural successors of the
  previous candidates), then a Viterbi search picks the cheapest path.
* Waveforms are joined by overlap-add: the previous unit continues past
  its end and is cross-faded into the next one. The next unit is shifted
  up to ±5 ms to the point of best cross-correlation, which keeps pitch
  periods aligned. Pause lengths follow the punctuation.

## Evaluation

Sentences not in either corpus (`tests/*_sentences.txt`) were synthesized
and transcribed by Whisper-small as an automatic intelligibility check:

| Voice | Word error rate | Notes |
|---|---|---|
| en | 3.5% | all errors are "7.30" / "4" written as digits; no misheard words |
| ru | 7.1% | one digit-format, "и" dropped once, "до самого" heard as "дворе ды" |

Synthesis is fast: about 200 s of speech in 0.6 s on one CPU core. Loading
a voice takes about 0.25 s.

## Limitations

* Prosody comes entirely from the selected units. There is no F0 or duration
  model, so questions are not given rising intonation, and the melody
  across joins can be uneven.
* English unknown-word rules are simple. Homographs (`read`, `live`) always
  take CMUdict's first pronunciation.
* Russian: no morphological agreement for numbers (always nominative,
  masculine, e.g. "21 книга" is read as "двадцать один книга"), and no
  homograph disambiguation (`замок`, `все/всё`) beyond what the dictionary
  and explicit `+` marks give.

## Building a voice from your own recordings

Recordings with transcripts but no phone labels need alignment first.
`ctts align` is a built-in forced aligner. It trains a 3-state model for
each sound on the recordings themselves, constrained by per-word timings.

```text
my_corpus/
  etc/txt.done.data     ( id "exact transcript" )     one line per recording
  wav/<id>.wav          mono, one sentence each
  words/<id>.txt        "start end word" per word, seconds
```

```sh
ctts align --lang en --corpus my_corpus --lexicon data/raw/lex/cmudict.dict   # writes my_corpus/lab/
ctts build --lang en --corpus my_corpus --lexicon data/raw/lex/cmudict.dict --out voices/en_me
```

Checked against CMU ARCTIC's own labels, with word timings taken from those
labels, 87% of English phone boundaries are within 20 ms (96% within 40 ms).
On the Russian corpus the figures are 79% and 94%.

`scripts/edge_dataset.py` makes such a corpus from an Edge TTS voice, with the
word timings the service reports. It is for private quality tests only;
delete the result with `rm -rf data/raw/edge-*`.

## Building a voice from another corpus

Any corpus in the Festvox layout works (`etc/txt.done.data`, `lab/*.lab`
with phone labels in the language's phone set, `wav/*.wav`):

```sh
ctts build --lang en --corpus path/to/cmu_us_bdl_arctic --lexicon data/raw/lex/cmudict.dict --out voices/en_bdl
```

All CMU ARCTIC speakers (`bdl`, `rms`, `clb`, `jmk`, `awb`, `ksp`) use the
same layout and phone set.

## Tests

```sh
cargo test
```

## Licence notes

The code in `src/ru.rs` contains letter-to-sound rules and phone lists
adapted from the msu_ru_nsh Festival voice (© 2005 Nickolay V. Shmyrev).
They were rewritten in Rust, and word-final obstruents are also devoiced
before voiceless consonants.

## Android app

`android/` is an Android text-to-speech engine (a `TextToSpeechService`), usable by TalkBack and
any app that speaks. It runs the same engine as the Linda add-on: `ctts serve`, built against
Android's C library with the NDK and shipped as `lib/<abi>/libctts.so`, as a child process.
It comes with the standard voices (`voices/en` and `voices/ru`); either voice reads Latin text in
English and Cyrillic text in Russian. Long text is spoken sentence by sentence, so speech starts
at once.

    ./scripts/build_android.sh      # needs the Android SDK and NDK under ~/Android/Sdk
    adb install dist/ConcatTTS-0.2.0.apk

Then choose "ConcatTTS" as the preferred engine in the system's text-to-speech settings.
The first start copies the voices out of the APK.

Voices of your own can be added for testing with
`TEST_VOICES="voices/my-en voices/my-ru" ./scripts/build_android.sh`. The app then offers a
choice between "Standard voices" and "Test voices"; the choice applies wherever an app asks only
for a language, as TalkBack does. The APK is signed with the debug key.

For testing, `adb shell am start -n org.concattts.tts/.MainActivity --es text "..." [--es voice ru]
[--es family test]` writes the speech, through the system TTS API, to the app's external files
directory as `test.wav`.
