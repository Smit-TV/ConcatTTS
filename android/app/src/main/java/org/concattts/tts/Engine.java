package org.concattts.tts;

import android.content.Context;
import android.content.res.AssetManager;
import android.util.Log;

import java.io.BufferedInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;

/**
 * The synthesis engine: the Rust program {@code ctts serve}, shipped as libctts.so and run as a
 * child process. It reads requests on stdin and answers on stdout (see src/server.rs). Voices
 * come in the APK's assets and are copied to the app's files on first use, because the engine
 * reads them from disk.
 */
final class Engine {
    private static final String TAG = "ConcatTTS";
    /** Bump when the voices in assets change, so installed copies are replaced. */
    private static final String VOICES_VERSION = "8";
    static final int SAMPLE_RATE = 24000;

    /** The family of the standard voices (a voice with no family file). */
    static final String DEFAULT_FAMILY = "default";

    /** A voice in the APK: its directory name, language (en or ru), family and display name. */
    static final class VoiceInfo {
        final String id, lang, family, name;

        VoiceInfo(String id, String lang, String family, String name) {
            this.id = id;
            this.lang = lang;
            this.family = family;
            this.name = name;
        }
    }

    private static Engine instance;
    private java.util.List<VoiceInfo> voiceList;

    private final Context context;
    private Process process;
    private OutputStream toEngine;
    private BufferedInputStream fromEngine;
    private int nextId = 1;

    static synchronized Engine get(Context context) {
        if (instance == null) {
            instance = new Engine(context.getApplicationContext());
        }
        return instance;
    }

    private Engine(Context context) {
        this.context = context;
    }

    /** The voices in the APK's assets, standard ones first. */
    synchronized java.util.List<VoiceInfo> voices() {
        if (voiceList != null) {
            return voiceList;
        }
        java.util.List<VoiceInfo> out = new java.util.ArrayList<>();
        AssetManager assets = context.getAssets();
        try {
            String[] ids = assets.list("voices");
            if (ids != null) {
                for (String id : ids) {
                    String lang = readAsset(assets, "voices/" + id + "/lang");
                    if (lang == null || !(lang.equals("en") || lang.equals("ru"))) {
                        continue;
                    }
                    String family = readAsset(assets, "voices/" + id + "/family");
                    String name = readAsset(assets, "voices/" + id + "/name");
                    out.add(new VoiceInfo(id, lang, family == null || family.isEmpty() ? DEFAULT_FAMILY : family,
                            name == null || name.isEmpty() ? id : name));
                }
            }
        } catch (IOException e) {
            Log.e(TAG, "listing voices", e);
        }
        out.sort((a, b) -> {
            boolean da = a.family.equals(DEFAULT_FAMILY), db = b.family.equals(DEFAULT_FAMILY);
            return da != db ? (da ? -1 : 1) : a.id.compareTo(b.id);
        });
        voiceList = out;
        return out;
    }

    /** The families of voices in the APK, standard first. */
    java.util.List<String> families() {
        java.util.List<String> out = new java.util.ArrayList<>();
        for (VoiceInfo v : voices()) {
            if (!out.contains(v.family)) {
                out.add(v.family);
            }
        }
        return out;
    }

    /** The voice of this family and language, or of the standard family, or any of the language. */
    VoiceInfo voiceFor(String family, String lang) {
        VoiceInfo any = null, standard = null;
        for (VoiceInfo v : voices()) {
            if (!v.lang.equals(lang)) {
                continue;
            }
            if (v.family.equals(family)) {
                return v;
            }
            if (v.family.equals(DEFAULT_FAMILY) && standard == null) {
                standard = v;
            }
            if (any == null) {
                any = v;
            }
        }
        return standard != null ? standard : any;
    }

    VoiceInfo voiceById(String id) {
        for (VoiceInfo v : voices()) {
            if (v.id.equals(id)) {
                return v;
            }
        }
        return null;
    }

    private static String readAsset(AssetManager assets, String path) {
        try (InputStream in = assets.open(path)) {
            return new String(readAll(in), StandardCharsets.UTF_8).trim();
        } catch (IOException e) {
            return null;
        }
    }

    File voicesDir() {
        return new File(context.getFilesDir(), "voices");
    }

    /** True once the voices are copied out of the APK. */
    boolean voicesInstalled() {
        File marker = new File(voicesDir(), ".version");
        try {
            return marker.exists() && VOICES_VERSION.equals(new String(readAll(new java.io.FileInputStream(marker)), StandardCharsets.UTF_8));
        } catch (IOException e) {
            return false;
        }
    }

    /** Copy the voices from the APK's assets, unless that is done. Takes a few seconds. */
    synchronized void installVoices() throws IOException {
        if (voicesInstalled()) {
            return;
        }
        long start = System.currentTimeMillis();
        File root = voicesDir();
        deleteTree(root);
        AssetManager assets = context.getAssets();
        String[] voices = assets.list("voices");
        if (voices == null || voices.length == 0) {
            throw new IOException("no voices in the APK");
        }
        byte[] buf = new byte[1 << 20];
        for (String voice : voices) {
            File dir = new File(root, voice);
            if (!dir.mkdirs() && !dir.isDirectory()) {
                throw new IOException("cannot create " + dir);
            }
            String[] files = assets.list("voices/" + voice);
            if (files == null) {
                continue;
            }
            for (String name : files) {
                File tmp = new File(dir, name + ".part");
                try (InputStream in = assets.open("voices/" + voice + "/" + name);
                     OutputStream out = new FileOutputStream(tmp)) {
                    int n;
                    while ((n = in.read(buf)) > 0) {
                        out.write(buf, 0, n);
                    }
                }
                if (!tmp.renameTo(new File(dir, name))) {
                    throw new IOException("cannot rename " + tmp);
                }
            }
        }
        try (OutputStream out = new FileOutputStream(new File(root, ".version"))) {
            out.write(VOICES_VERSION.getBytes(StandardCharsets.UTF_8));
        }
        Log.i(TAG, "voices installed in " + (System.currentTimeMillis() - start) + " ms");
    }

    private synchronized void ensureRunning() throws IOException {
        if (process != null && process.isAlive()) {
            return;
        }
        installVoices();
        String binary = context.getApplicationInfo().nativeLibraryDir + "/libctts.so";
        ProcessBuilder pb = new ProcessBuilder(binary, "serve", "--voices", voicesDir().getPath(),
                "--rate", Integer.toString(SAMPLE_RATE));
        pb.redirectErrorStream(false);
        process = pb.start();
        toEngine = process.getOutputStream();
        fromEngine = new BufferedInputStream(process.getInputStream(), 1 << 16);
        // Log the engine's diagnostics (and keep its stderr pipe from filling up).
        final InputStream err = process.getErrorStream();
        Thread t = new Thread(() -> {
            try (java.io.BufferedReader r = new java.io.BufferedReader(new java.io.InputStreamReader(err, StandardCharsets.UTF_8))) {
                String line;
                while ((line = r.readLine()) != null) {
                    Log.i(TAG, "engine: " + line);
                }
            } catch (IOException ignored) {
            }
        }, "ctts-stderr");
        t.setDaemon(true);
        t.start();
        String ready = readLine();
        if (ready == null || !ready.startsWith("READY")) {
            String exit = "";
            try {
                if (process.waitFor(2, java.util.concurrent.TimeUnit.SECONDS)) {
                    exit = " (exit code " + process.exitValue() + ")";
                }
            } catch (InterruptedException ignored) {
            }
            stopProcess();
            throw new IOException("engine did not start: " + ready + exit + "; voices in " + voicesDir()
                    + ": " + java.util.Arrays.toString(voicesDir().list()));
        }
    }

    /** Load a voice now, so the first sentence is not delayed by it. */
    synchronized void preload(String voiceId) {
        try {
            ensureRunning();
            send("LOAD " + voiceId + "\n");
            String reply = readLine();
            if (reply == null || !reply.startsWith("LOADED")) {
                Log.w(TAG, "load " + voiceId + ": " + reply);
            }
        } catch (IOException e) {
            Log.e(TAG, "preload failed", e);
            stopProcess();
        }
    }

    /**
     * Synthesize one piece of text; returns 16-bit mono PCM at {@link #SAMPLE_RATE}.
     *
     * @param voice a voice id, or auto:&lt;lang&gt;:&lt;family&gt; to choose by script
     */
    synchronized byte[] speak(String voice, float rate, float pitch, String text) throws IOException {
        ensureRunning();
        int id = nextId++;
        String clean = text.replaceAll("[\\t\\r\\n]+", " ").trim();
        if (clean.isEmpty()) {
            return new byte[0];
        }
        try {
            send(String.format(java.util.Locale.ROOT, "SPEAK %d %s %.3f %.3f 1 0\t%s\n", id, voice, rate, pitch, clean));
            ByteArrayOutputStream audio = new ByteArrayOutputStream();
            while (true) {
                String line = readLine();
                if (line == null) {
                    throw new IOException("engine exited");
                }
                String[] parts = line.split(" ", 3);
                if (parts[0].equals("AUDIO")) {
                    int n = Integer.parseInt(parts[2].trim());
                    byte[] pcm = new byte[n];
                    int off = 0;
                    while (off < n) {
                        int r = fromEngine.read(pcm, off, n - off);
                        if (r < 0) {
                            throw new IOException("engine exited");
                        }
                        off += r;
                    }
                    audio.write(pcm);
                } else if (parts[0].equals("DONE")) {
                    return audio.toByteArray();
                } else if (parts[0].equals("ERROR")) {
                    throw new IOException(line);
                }
            }
        } catch (IOException | RuntimeException e) {
            stopProcess(); // the stream may be out of step; start afresh next time
            throw e instanceof IOException ? (IOException) e : new IOException(e);
        }
    }

    synchronized void stopProcess() {
        if (process != null) {
            process.destroy();
            process = null;
        }
    }

    private void send(String s) throws IOException {
        toEngine.write(s.getBytes(StandardCharsets.UTF_8));
        toEngine.flush();
    }

    private String readLine() throws IOException {
        ByteArrayOutputStream line = new ByteArrayOutputStream();
        int c;
        while ((c = fromEngine.read()) != -1) {
            if (c == '\n') {
                return line.toString(StandardCharsets.UTF_8.name());
            }
            line.write(c);
        }
        return line.size() > 0 ? line.toString(StandardCharsets.UTF_8.name()) : null;
    }

    private static byte[] readAll(InputStream in) throws IOException {
        try (InputStream i = in) {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] b = new byte[4096];
            int n;
            while ((n = i.read(b)) > 0) {
                out.write(b, 0, n);
            }
            return out.toByteArray();
        }
    }

    private static void deleteTree(File f) {
        File[] kids = f.listFiles();
        if (kids != null) {
            for (File k : kids) {
                deleteTree(k);
            }
        }
        //noinspection ResultOfMethodCallIgnored
        f.delete();
    }
}
