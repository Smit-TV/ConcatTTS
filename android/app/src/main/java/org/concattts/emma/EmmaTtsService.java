package org.concattts.emma;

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
 * The Android text-to-speech engine. Two voices, Emma English (en-US) and Emma Russian (ru-RU);
 * either reads Latin text in English and Cyrillic text in Russian, so mixed text works whichever
 * is selected.
 */
public class EmmaTtsService extends TextToSpeechService {
    private static final String TAG = "ConcatTTS";
    static final String VOICE_EN = "emma-en";
    static final String VOICE_RU = "emma-ru";

    private volatile boolean stopped;
    private volatile String language = "eng";
    private volatile String country = "USA";

    @Override
    public void onCreate() {
        super.onCreate();
        // Copy the voices and start the engine early, off the main thread.
        Thread t = new Thread(() -> Engine.get(this).preload(VOICE_EN), "ctts-preload");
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
            Engine.get(this).preload(ru ? VOICE_RU : VOICE_EN);
        }
        return result;
    }

    @Override
    public List<Voice> onGetVoices() {
        List<Voice> voices = new ArrayList<>();
        Set<String> features = new HashSet<>();
        voices.add(new Voice(VOICE_EN, Locale.US, Voice.QUALITY_NORMAL, Voice.LATENCY_LOW, false, features));
        voices.add(new Voice(VOICE_RU, new Locale("ru", "RU"), Voice.QUALITY_NORMAL, Voice.LATENCY_LOW, false, features));
        return voices;
    }

    @Override
    public int onIsValidVoiceName(String voiceName) {
        return VOICE_EN.equals(voiceName) || VOICE_RU.equals(voiceName) ? TextToSpeech.SUCCESS : TextToSpeech.ERROR;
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
        if (isRussian(lang)) {
            return VOICE_RU;
        }
        return isEnglish(lang) ? VOICE_EN : null;
    }

    @Override
    protected void onStop() {
        stopped = true;
    }

    @Override
    protected void onSynthesizeText(SynthesisRequest request, SynthesisCallback callback) {
        stopped = false;
        String voiceName = request.getVoiceName();
        boolean ru = VOICE_RU.equals(voiceName) || (voiceName == null || voiceName.isEmpty()) && isRussian(request.getLanguage());
        // auto: Latin text in English, Cyrillic in Russian; other text in the voice's language.
        String engineVoice = ru ? "auto:ru:emma" : "auto:en:emma";
        float rate = Math.max(0.25f, Math.min(4f, request.getSpeechRate() / 100f));
        float pitch = Math.max(0.5f, Math.min(2f, request.getPitch() / 100f));
        String text = request.getCharSequenceText() != null ? request.getCharSequenceText().toString() : "";

        if (callback.start(Engine.SAMPLE_RATE, AudioFormat.ENCODING_PCM_16BIT, 1) != TextToSpeech.SUCCESS) {
            return;
        }
        Engine engine = Engine.get(this);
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
