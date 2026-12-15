package org.concattts.emma;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.os.Bundle;
import android.speech.tts.TextToSpeech;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.Locale;

/** Status, a test box, and a way into the system's text-to-speech settings. */
public class MainActivity extends Activity {
    private TextToSpeech tts;
    private TextView status;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        int pad = (int) (16 * getResources().getDisplayMetrics().density);
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(pad, pad, pad, pad);

        TextView about = new TextView(this);
        about.setText("ConcatTTS Emma: a concatenative English and Russian speech engine.\n\n"
                + "Private test build. The Emma voices are made from Microsoft Edge TTS output "
                + "and must not be shared or published.\n\n"
                + "To use it with TalkBack, choose \"ConcatTTS Emma\" as the preferred engine "
                + "in the text-to-speech settings.");
        about.setTextSize(16);
        box.addView(about);

        status = new TextView(this);
        status.setTextSize(16);
        status.setPadding(0, pad, 0, pad);
        status.setText("Preparing voices (the first start copies them, about half a minute)…");
        box.addView(status);

        EditText input = new EditText(this);
        input.setText("Hello! This is Emma. Привет, это Эмма.");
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

        // Test hook: am start -n org.concattts.emma/.MainActivity --es text "..." [--es voice emma-ru]
        // writes the speech to the app's external files dir as test.wav, through the system TTS API.
        final String testText = getIntent().getStringExtra("text");
        final String testVoice = getIntent().getStringExtra("voice");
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
