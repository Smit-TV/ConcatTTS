package org.concattts.emma;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.speech.tts.TextToSpeech;

/** The sentence the system's text-to-speech settings play as an example. */
public class GetSampleText extends Activity {
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        String lang = getIntent().getStringExtra("language");
        boolean ru = lang != null && (lang.startsWith("ru"));
        Intent result = new Intent();
        result.putExtra("sampleText", ru
                ? "Это пример синтеза речи голосом Эммы."
                : "This is an example of speech synthesis with Emma's voice.");
        setResult(TextToSpeech.LANG_AVAILABLE, result);
        finish();
    }
}
