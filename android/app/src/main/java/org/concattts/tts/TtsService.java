package org.concattts.tts;

import android.content.Context;
import android.media.AudioFormat;
import android.speech.tts.SynthesisCallback;
import android.speech.tts.SynthesisRequest;
import android.speech.tts.TextToSpeech;
import android.speech.tts.TextToSpeechService;
import android.speech.tts.Voice;
import android.util.Log;

import java.io.IOException;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;

/**
 * The Android text-to-speech engine. Its voices are the ones in the APK, in families (the
 * standard voices, and any others it was built with); each family has an English (en-US) and a
 * Russian (ru-RU) voice. A voice reads Latin text in English and Cyrillic text in Russian with
 * its family's voices, so mixed text works whichever is selected. Which family speaks when an
 * app asks only for a language is chosen in the app (see {@link #family}).
 */
public class TtsService extends TextToSpeechService {
    private static final String TAG = "ConcatTTS";
    static final String PREFS = "settings";
    static final String PREF_FAMILY = "family";

    private volatile boolean stopped;
    private volatile String language = "eng";
    private volatile String country = "USA";

    /** The voice family chosen in the app, standard by default. */
    static String family(Context context) {
        return context.getSharedPreferences(PREFS, MODE_PRIVATE).getString(PREF_FAMILY, Engine.DEFAULT_FAMILY);
    }

    @Override
    public void onCreate() {
        super.onCreate();
        // Copy the voices and start the engine early, off the main thread.
        Thread t = new Thread(() -> {
            Engine engine = Engine.get(this);
            Engine.VoiceInfo v = engine.voiceFor(family(this), "en");
            if (v != null) {
                engine.preload(v.id);
            }
        }, "ctts-preload");
        t.setDaemon(true);
        t.start();
    }

    @Override
    public void onDestroy() {
        Engine.get(this).stopProcess();
        super.onDestroy();
    }

    private static boolean isRussian(String lang) {
        return lang != null && (lang.equalsIgnoreCase("rus") || lang.equalsIgnoreCase("ru"));
    }

    private static boolean isEnglish(String lang) {
        return lang != null && (lang.equalsIgnoreCase("eng") || lang.equalsIgnoreCase("en"));
    }

    private static Locale locale(String lang) {
        return lang.equals("ru") ? new Locale("ru", "RU") : Locale.US;
    }

    @Override
    protected int onIsLanguageAvailable(String lang, String country, String variant) {
        if (isEnglish(lang)) {
            return "USA".equalsIgnoreCase(country) || "US".equalsIgnoreCase(country)
                    ? TextToSpeech.LANG_COUNTRY_AVAILABLE : TextToSpeech.LANG_AVAILABLE;
        }
        if (isRussian(lang)) {
            return "RUS".equalsIgnoreCase(country) || "RU".equalsIgnoreCase(country)
                    ? TextToSpeech.LANG_COUNTRY_AVAILABLE : TextToSpeech.LANG_AVAILABLE;
        }
        return TextToSpeech.LANG_NOT_SUPPORTED;
    }

    @Override
    protected String[] onGetLanguage() {
        return new String[] {language, country, ""};
    }

    @Override
    protected int onLoadLanguage(String lang, String country, String variant) {
        int result = onIsLanguageAvailable(lang, country, variant);
        if (result >= TextToSpeech.LANG_AVAILABLE) {
            boolean ru = isRussian(lang);
            this.language = ru ? "rus" : "eng";
            this.country = ru ? "RUS" : "USA";
            Engine engine = Engine.get(this);
            Engine.VoiceInfo v = engine.voiceFor(family(this), ru ? "ru" : "en");
            if (v != null) {
                engine.preload(v.id);
            }
        }
        return result;
    }

    @Override
    public List<Voice> onGetVoices() {
        List<Voice> voices = new ArrayList<>();
        Set<String> features = new HashSet<>();
        for (Engine.VoiceInfo v : Engine.get(this).voices()) {
            voices.add(new Voice(v.id, locale(v.lang), Voice.QUALITY_NORMAL, Voice.LATENCY_LOW, false, features));
        }
        return voices;
    }

    @Override
    public int onIsValidVoiceName(String voiceName) {
        return Engine.get(this).voiceById(voiceName) != null ? TextToSpeech.SUCCESS : TextToSpeech.ERROR;
    }

    @Override
    public int onLoadVoice(String voiceName) {
        if (onIsValidVoiceName(voiceName) != TextToSpeech.SUCCESS) {
            return TextToSpeech.ERROR;
        }
        Engine.get(this).preload(voiceName);
        return TextToSpeech.SUCCESS;
    }

    @Override
    public String onGetDefaultVoiceNameFor(String lang, String country, String variant) {
        String l = isRussian(lang) ? "ru" : isEnglish(lang) ? "en" : null;
        if (l == null) {
            return null;
        }
        Engine.VoiceInfo v = Engine.get(this).voiceFor(family(this), l);
        return v != null ? v.id : null;
    }

    @Override
    protected void onStop() {
        stopped = true;
    }

    @Override
    protected void onSynthesizeText(SynthesisRequest request, SynthesisCallback callback) {
        stopped = false;
        Engine engine = Engine.get(this);
        // The requested voice's family and language; with no voice, the language's voice of the
        // family chosen in the app.
        Engine.VoiceInfo voice = engine.voiceById(request.getVoiceName());
        String lang = voice != null ? voice.lang : isRussian(request.getLanguage()) ? "ru" : "en";
        String family = voice != null ? voice.family : family(this);
        // auto: Latin text in English, Cyrillic in Russian; other text in the voice's language.
        String engineVoice = "auto:" + lang + ":" + family;
        float rate = Math.max(0.25f, Math.min(4f, request.getSpeechRate() / 100f));
        float pitch = Math.max(0.5f, Math.min(2f, request.getPitch() / 100f));
        String text = request.getCharSequenceText() != null ? request.getCharSequenceText().toString() : "";

        if (callback.start(Engine.SAMPLE_RATE, AudioFormat.ENCODING_PCM_16BIT, 1) != TextToSpeech.SUCCESS) {
            return;
        }
        int max = callback.getMaxBufferSize();
        try {
            List<String> pieces = Text.splitSentences(text);
            for (int i = 0; i < pieces.size() && !stopped; i++) {
                if (i > 0) {
                    int gap = (int) (Text.SENTENCE_GAP_MS / Math.max(1f, rate));
                    if (!write(callback, new byte[Engine.SAMPLE_RATE * gap / 1000 * 2], max)) {
                        return;
                    }
                }
                byte[] pcm = engine.speak(engineVoice, rate, pitch, pieces.get(i));
                if (stopped || !write(callback, pcm, max)) {
                    return;
                }
            }
            callback.done();
        } catch (IOException e) {
            Log.e(TAG, "synthesis failed", e);
            callback.error(TextToSpeech.ERROR_SYNTHESIS);
        }
    }

    private boolean write(SynthesisCallback callback, byte[] pcm, int max) {
        for (int off = 0; off < pcm.length; off += max) {
            if (stopped) {
                return false;
            }
            int n = Math.min(max, pcm.length - off);
            if (callback.audioAvailable(pcm, off, n) != TextToSpeech.SUCCESS) {
                return false;
            }
        }
        return true;
    }
}
