package org.concattts.emma;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Splitting text into sentences, as the Linda add-on does, so speech starts sooner. */
final class Text {
    /** Text shorter than this is not split: synthesis of a short sentence takes milliseconds. */
    static final int SPLIT_MIN_CHARS = 60;
    /** Silence between split pieces, on top of the ~100 ms the engine ends each with. */
    static final int SENTENCE_GAP_MS = 300;

    private static final Set<String> ABBREVIATIONS = new HashSet<>(Arrays.asList(
            "mr mrs ms dr st jr sr vs etc eg ie no fig vol prof inc ltd co т г гг см стр им др тыс млн руб".split(" ")));
    private static final Pattern SENTENCE_END = Pattern.compile("(?<=[.!?…;:])\\s+|\\n+");
    private static final Pattern NON_WORD = Pattern.compile("[^\\p{L}\\p{N}]+");

    private Text() {
    }

    static List<String> splitSentences(String text) {
        List<String> pieces = new ArrayList<>();
        if (text.length() < SPLIT_MIN_CHARS) {
            if (!text.trim().isEmpty()) {
                pieces.add(text.trim());
            }
            return pieces;
        }
        StringBuilder current = new StringBuilder();
        int start = 0;
        Matcher m = SENTENCE_END.matcher(text);
        while (m.find()) {
            current.append(text, start, m.start());
            start = m.end();
            String cur = current.toString();
            String[] words = NON_WORD.split(cur.replaceAll("[.!?…;: ]+$", "").toLowerCase(Locale.ROOT));
            String last = words.length > 0 ? words[words.length - 1] : "";
            if (cur.endsWith(".") && (ABBREVIATIONS.contains(last) || last.length() == 1)) {
                current.append(' ');
                continue;
            }
            if (cur.trim().length() >= SPLIT_MIN_CHARS) {
                pieces.add(cur.trim());
                current.setLength(0);
            } else {
                current.append(' ');
            }
        }
        current.append(text.substring(start));
        String rest = current.toString().trim();
        if (!rest.isEmpty()) {
            if (!pieces.isEmpty() && rest.length() < 15) {
                pieces.set(pieces.size() - 1, pieces.get(pieces.size() - 1) + " " + rest);
            } else {
                pieces.add(rest);
            }
        }
        return pieces;
    }
}
