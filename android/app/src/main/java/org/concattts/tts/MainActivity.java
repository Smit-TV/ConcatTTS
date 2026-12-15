package org.concattts.tts;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.os.Bundle;
import android.speech.tts.TextToSpeech;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.RadioButton;
import android.widget.RadioGroup;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.List;
import java.util.Locale;

/** Status, the choice of voices, a test box, and a way into the system's text-to-speech settings. */
public class MainActivity extends Activity {
    private TextToSpeech tts;
    private TextView status;

    /** How a voice family is shown: "Standard voices", "Test voices", … */
    static String familyLabel(String family) {
        if (family.equals(Engine.DEFAULT_FAMILY)) {
            return "Standard voices";
        }
        return Character.toUpperCase(family.charAt(0)) + family.substring(1) + " voices";
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        int pad = (int) (16 * getResources().getDisplayMetrics().density);
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(pad, pad, pad, pad);

        TextView about = new TextView(this);
        about.setText("ConcatTTS: a concatenative English and Russian speech engine.\n\n"
                + "To use it with TalkBack, choose \"ConcatTTS\" as the preferred engine "
                + "in the text-to-speech settings.");
        about.setTextSize(16);
        box.addView(about);

        status = new TextView(this);
        status.setTextSize(16);
        status.setPadding(0, pad, 0, pad);
        status.setText("Preparing voices (the first start copies them)…");
        box.addView(status);

        // The voice family that speaks when an app asks only for a language (as TalkBack does).
        Engine engine = Engine.get(this);
        List<String> families = engine.families();
        if (families.size() > 1) {
            TextView label = new TextView(this);
            label.setText("Voice");
            label.setTextSize(18);
            box.addView(label);
            RadioGroup group = new RadioGroup(this);
            group.setContentDescription("Voice");
            String current = TtsService.family(this);
            for (String f : families) {
                RadioButton b = new RadioButton(this);
                b.setText(familyLabel(f));
                b.setTextSize(16);
                b.setId(android.view.View.generateViewId());
                b.setChecked(f.equals(current));
                b.setOnCheckedChangeListener((button, checked) -> {
                    if (checked) {
                        getSharedPreferences(TtsService.PREFS, MODE_PRIVATE).edit().putString(TtsService.PREF_FAMILY, f).apply();
                    }
                });
                group.addView(b);
            }
            box.addView(group);
        }

        EditText input = new EditText(this);
        input.setText("Hello! This is a speech synthesizer. Привет, это синтезатор речи.");
        input.setContentDescription("Text to speak");
        box.addView(input, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        Button speak = new Button(this);
        speak.setText("Speak");
        speak.setOnClickListener(v -> {
            if (tts != null) {
                tts.speak(input.getText().toString(), TextToSpeech.QUEUE_FLUSH, null, "test");
            }
        });
        box.addView(speak);

        Button settings = new Button(this);
        settings.setText("Open text-to-speech settings");
        settings.setOnClickListener(v -> {
            try {
                startActivity(new Intent("com.android.settings.TTS_SETTINGS"));
            } catch (ActivityNotFoundException e) {
                startActivity(new Intent(android.provider.Settings.ACTION_SETTINGS));
            }
        });
        box.addView(settings);

        ScrollView scroll = new ScrollView(this);
        scroll.addView(box);
        setContentView(scroll);

        new Thread(() -> {
            String msg;
            try {
                long t = System.currentTimeMillis();
                Engine.get(this).installVoices();
                msg = "Voices ready (" + (System.currentTimeMillis() - t) / 1000 + " s).";
            } catch (Exception e) {
                msg = "Could not prepare the voices: " + e.getMessage();
            }
            final String m = msg;
            runOnUiThread(() -> {
                status.setText(m);
                status.announceForAccessibility(m);
            });
        }, "ctts-install").start();

        // Test hook: am start -n org.concattts.tts/.MainActivity --es text "..." [--es voice <id>]
        // [--es family <family>] writes the speech to the app's external files dir as test.wav,
        // through the system TTS API. --es family also sets the chosen family.
        final String testText = getIntent().getStringExtra("text");
        final String testVoice = getIntent().getStringExtra("voice");
        final String testFamily = getIntent().getStringExtra("family");
        if (testFamily != null) {
            getSharedPreferences(TtsService.PREFS, MODE_PRIVATE).edit().putString(TtsService.PREF_FAMILY, testFamily).commit();
        }
        tts = new TextToSpeech(this, s -> {
            if (s != TextToSpeech.SUCCESS) {
                return;
            }
            tts.setLanguage(Locale.US);
            if (testText != null) {
                if (testVoice != null) {
                    for (android.speech.tts.Voice v : tts.getVoices()) {
                        if (v.getName().equals(testVoice)) {
                            tts.setVoice(v);
                        }
                    }
                }
                java.io.File out = new java.io.File(getExternalFilesDir(null), "test.wav");
                tts.synthesizeToFile(testText, null, out, "test");
            }
        }, getPackageName());
    }

    @Override
    protected void onDestroy() {
        if (tts != null) {
            tts.shutdown();
        }
        super.onDestroy();
    }
}
