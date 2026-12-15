//! ctts — a concatenative (unit-selection) text-to-speech synthesizer for
//! English and Russian.

mod align;
mod cart;
mod dsp;
mod en;
mod eval;
mod frontend;
mod lts;
mod ru;
mod server;
mod synth;
mod text;
mod voice;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use frontend::{Frontend, Lang};
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Parser)]
#[command(name = "ctts", version, about = "Concatenative text-to-speech for English and Russian")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Build a voice from a labelled corpus (Festvox layout: etc/ lab/ wav/).
    Build {
        #[arg(long, value_enum)]
        lang: Lang,
        /// Corpus directory.
        #[arg(long)]
        corpus: PathBuf,
        /// Pronunciation lexicon (CMUdict for en, msu_ru_nsh_dict.scm for ru).
        #[arg(long)]
        lexicon: PathBuf,
        /// Output voice directory.
        #[arg(long)]
        out: PathBuf,
        /// Use only the first N utterances (for quick tests).
        #[arg(long)]
        limit: Option<usize>,
        /// Leave out every N-th utterance, for `compare`.
        #[arg(long)]
        holdout: Option<usize>,
        /// Display name of the voice (shown by screen readers).
        #[arg(long)]
        name: Option<String>,
        /// Voice family: the automatic voice pairs an English and a Russian voice of one family.
        #[arg(long)]
        family: Option<String>,
    },
    /// Synthesize speech.
    Say {
        /// Voice directory created by `build`.
        #[arg(long, short)]
        voice: PathBuf,
        /// Text to speak; read from stdin if omitted.
        #[arg(long, short)]
        text: Option<String>,
        /// Output WAV file, or "-" for stdout.
        #[arg(long, short, default_value = "out.wav")]
        out: String,
        /// Speaking rate (1.0 = natural, 1.2 = 20% faster).
        #[arg(long, default_value_t = 1.0)]
        rate: f32,
        /// Treat each input line as a separate utterance, writing
        /// OUT_0001.wav, OUT_0002.wav, ...
        #[arg(long)]
        lines: bool,
        /// Print the selected units.
        #[arg(long)]
        verbose: bool,
        /// Override a selection weight, e.g. --set join_f0=12 (repeatable).
        #[arg(long = "set")]
        set: Vec<String>,
    },
    /// Make phone labels (lab/) for a corpus with wav/, words/ (word timings) and etc/txt.done.data.
    Align {
        #[arg(long, value_enum)]
        lang: Lang,
        #[arg(long)]
        corpus: PathBuf,
        /// Pronunciation lexicon, as for `build`.
        #[arg(long)]
        lexicon: PathBuf,
        #[arg(long, default_value_t = 6)]
        iterations: usize,
        /// Let the aligner pick among the dictionary's alternative
        /// pronunciations (English), e.g. a reduced "to".
        #[arg(long)]
        variants: bool,
    },
    /// Compare synthesis with held-out recordings of the voice's own corpus (see `build --holdout`).
    Compare {
        #[arg(long, short)]
        voice: PathBuf,
        #[arg(long)]
        corpus: PathBuf,
        #[arg(long)]
        holdout: usize,
        /// Override a selection weight, e.g. --set join_f0=12 (repeatable).
        #[arg(long = "set")]
        set: Vec<String>,
        /// Write the synthesized held-out sentences here as WAV files.
        #[arg(long)]
        wav_dir: Option<PathBuf>,
    },
    /// Run a synthesis server on stdin/stdout (used by the Linda/NVDA add-on).
    Serve {
        /// Directory holding voice directories (made by `build`).
        #[arg(long)]
        voices: PathBuf,
        /// Output sample rate; voices recorded at other rates are resampled.
        #[arg(long)]
        rate: Option<u32>,
    },
    /// Show the phones the front end predicts for some text.
    Phones {
        #[arg(long, short)]
        voice: PathBuf,
        #[arg(long, short)]
        text: Option<String>,
        /// Read letter by letter, as in a screen reader's character mode.
        #[arg(long)]
        spell: bool,
    },
}

fn read_text(t: Option<String>) -> Result<String> {
    match t {
        Some(t) => Ok(t),
        None => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s)?;
            Ok(s)
        }
    }
}

fn build(lang: Lang, corpus: &Path, lexicon: &Path, out: &Path, limit: Option<usize>, holdout: Option<usize>) -> Result<()> {
    let t0 = Instant::now();
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    let fe = Frontend::load(lang, lexicon)?;
    eprintln!("building {} voice from {}", lang.as_str(), corpus.display());
    let (voice, rep) = voice::Voice::build(corpus, &fe, limit, holdout)?;
    voice.save(&out.join("voice.bin"))?;
    std::fs::copy(lexicon, out.join(lang.lexicon_name()))?;
    if lang == Lang::Ru {
        let accents = lexicon.with_file_name(crate::ru::ACCENTS_FILE);
        if accents.exists() {
            std::fs::copy(&accents, out.join(crate::ru::ACCENTS_FILE))?;
        }
        let tree = lexicon.with_file_name("msu_ru_nsh_stress.tree");
        if tree.exists() {
            std::fs::copy(&tree, out.join("msu_ru_nsh_stress.tree"))?;
        }
    }
    std::fs::write(out.join("lang"), lang.as_str())?;
    eprintln!(
        "done: {} utterances, {:.1} min of speech, {} phones, {} half-phone units, {} phone types",
        rep.utterances,
        rep.seconds / 60.0,
        rep.phones,
        voice.units.len(),
        voice.phones.len()
    );
    eprintln!(
        "front end agreed with the labels on {:.1}% of phones; built in {:.1}s",
        100.0 * (1.0 - rep.mismatched as f32 / rep.phones.max(1) as f32),
        t0.elapsed().as_secs_f32()
    );
    Ok(())
}

fn write_wav(out: &str, wav: &[f32], rate: u32) -> Result<()> {
    let bytes = dsp::wav_bytes(wav, rate)?;
    if out == "-" {
        std::io::stdout().write_all(&bytes)?;
    } else {
        std::fs::write(out, bytes).with_context(|| format!("writing {out}"))?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Build { lang, corpus, lexicon, out, limit, holdout, name, family } => {
            build(lang, &corpus, &lexicon, &out, limit, holdout)?;
            for (file, value) in [("name", name), ("family", family)] {
                if let Some(v) = value {
                    std::fs::write(out.join(file), v)?;
                }
            }
            Ok(())
        }
        Cmd::Compare { voice, corpus, holdout, set, wav_dir } => {
            let fe = Frontend::from_voice_dir(&voice)?;
            let v = voice::Voice::load(&voice.join("voice.bin"))?;
            let mut w = synth::Weights::default();
            for a in &set {
                w.set(a)?;
            }
            let r = eval::compare(&v, &fe, w, &corpus, holdout, wav_dir.as_deref())?;
            println!(
                "{} sentences: spectral distance {:.3}, pitch: median error {:.0} cents, {:.0}% within a semitone; duration ratio {:.2}, joins {:.1}%",
                r.sentences, r.spectral, r.pitch_cents, r.pitch_within_semitone, r.duration_ratio, r.join_pct
            );
            Ok(())
        }
        Cmd::Align { lang, corpus, lexicon, iterations, variants } => {
            let t0 = Instant::now();
            let fe = Frontend::load(lang, &lexicon)?;
            let r = align::align_corpus(&corpus, &fe, iterations, variants)?;
            eprintln!(
                "aligned {} utterances ({} skipped): {} phones, {} pauses, log-likelihood/frame {:.2}, in {:.1}s",
                r.utterances, r.skipped, r.phones, r.pauses, r.loglik_per_frame, t0.elapsed().as_secs_f32()
            );
            Ok(())
        }
        Cmd::Serve { voices, rate } => {
            let mut srv = server::Server::new(&voices, rate)?;
            let stdout = std::io::stdout();
            srv.run(std::io::stdin().lock(), std::io::BufWriter::new(stdout.lock()))
        }
        Cmd::Phones { voice, text, spell } => {
            let fe = Frontend::from_voice_dir(&voice)?;
            let text = read_text(text)?;
            let segs = if spell { fe.analyze_spelled(&text) } else { fe.analyze(&text) };
            let mut line = String::new();
            for s in segs {
                if s.is_pau() {
                    line.push_str("| ");
                    continue;
                }
                if s.word_initial && !line.ends_with("| ") && !line.is_empty() {
                    line.push_str("· ");
                }
                line.push_str(&s.phone);
                if s.stressed && !fe.inherent_stress(&s.phone) {
                    line.push('1');
                }
                line.push(' ');
            }
            println!("{}", line.trim_end());
            Ok(())
        }
        Cmd::Say { voice, text, out, rate, lines, verbose, set } => {
            if !(0.5..=2.0).contains(&rate) {
                bail!("--rate must be between 0.5 and 2.0");
            }
            let t0 = Instant::now();
            let fe = Frontend::from_voice_dir(&voice)?;
            let v = voice::Voice::load(&voice.join("voice.bin"))?;
            eprintln!("loaded voice in {:.2}s", t0.elapsed().as_secs_f32());
            let mut syn = synth::Synthesizer::new(&v, &fe);
            syn.verbose = verbose;
            for a in &set {
                syn.weights.set(a)?;
            }
            if lines {
                let input: Box<dyn BufRead> = match text {
                    Some(t) => Box::new(std::io::Cursor::new(t.into_bytes())),
                    None => Box::new(std::io::stdin().lock()),
                };
                let stem = out.trim_end_matches(".wav");
                let mut k = 0;
                for line in input.lines() {
                    let line = line?;
                    if line.trim().is_empty() {
                        continue;
                    }
                    k += 1;
                    let (wav, _) = syn.synthesize(&line, rate);
                    let path = format!("{stem}_{k:04}.wav");
                    write_wav(&path, &wav, v.sample_rate)?;
                    eprintln!("{path}: {line}");
                }
                return Ok(());
            }
            let text = read_text(text)?;
            let t1 = Instant::now();
            let (wav, stats) = syn.synthesize(&text, rate);
            write_wav(&out, &wav, v.sample_rate)?;
            eprintln!(
                "{:.2}s of audio in {:.2}s ({} half-phones, {} joins)",
                wav.len() as f32 / v.sample_rate as f32,
                t1.elapsed().as_secs_f32(),
                stats.targets,
                stats.joins
            );
            Ok(())
        }
    }
}
