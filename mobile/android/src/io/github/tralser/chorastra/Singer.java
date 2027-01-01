package io.github.tralser.chorastra;

import android.media.AudioAttributes;
import android.media.MediaDataSource;
import android.media.MediaPlayer;
import android.speech.tts.TextToSpeech;
import android.speech.tts.UtteranceProgressListener;
import android.util.Base64;
import java.io.IOException;
import java.util.Locale;

/** What is heard: the music of a chat, which the computer writes, and an answer read aloud with the voice of the phone. */
final class Singer {
    private final Main main;
    private final Runnable changed;
    private MediaPlayer player;
    private double beat;
    private int columns;
    private TextToSpeech reader;
    /** The answer that is being read, or null. */
    private String reading;

    /** `changed` runs when something begins to sound, and when it ends. */
    Singer(Main main, Runnable changed) {
        this.main = main;
        this.changed = changed;
    }

    boolean isSinging() {
        return player != null;
    }

    void sing(String wav, double beat, int columns) {
        silence();
        byte[] sound = Base64.decode(wav, Base64.DEFAULT);
        MediaPlayer next = new MediaPlayer();
        try {
            next.setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build());
            next.setDataSource(new Kept(sound));
            next.setOnCompletionListener(ended -> silence());
            next.prepare();
            next.start();
        } catch (IOException | RuntimeException noSound) {
            next.release();
            return;
        }
        player = next;
        this.beat = beat;
        this.columns = columns;
        changed.run();
    }

    /** Which question sounds now, counted from the last one, or -1. */
    int now() {
        if (player == null || beat <= 0) {
            return -1;
        }
        int column = (int) (player.getCurrentPosition() / 1000.0 / beat);
        return column < columns ? columns - 1 - column : -1;
    }

    boolean isReading(String answer) {
        return answer.equals(reading);
    }

    void read(String answer, String said) {
        silence();
        reading = answer;
        if (reader == null) {
            reader = new TextToSpeech(main, how -> main.runOnUiThread(() -> {
                if (how == TextToSpeech.SUCCESS && reader != null) {
                    say(said);
                } else {
                    silence();
                    main.tell(main.getString(R.string.no_voice));
                }
            }));
        } else {
            say(said);
        }
        changed.run();
    }

    private void say(String said) {
        reader.setLanguage(Locale.getDefault());
        reader.setOnUtteranceProgressListener(new UtteranceProgressListener() {
            @Override
            public void onStart(String part) {}

            @Override
            public void onDone(String part) {
                if (part.equals("last")) {
                    main.runOnUiThread(Singer.this::silence);
                }
            }

            @Override
            @Deprecated
            public void onError(String part) {
                main.runOnUiThread(Singer.this::silence);
            }
        });
        String[] parts = Prose.plain(said).split("\n+");
        reader.speak("", TextToSpeech.QUEUE_FLUSH, null, "first");
        for (String part : parts) {
            for (int from = 0; from < part.length(); from += 3000) {
                reader.speak(part.substring(from, Math.min(part.length(), from + 3000)), TextToSpeech.QUEUE_ADD, null, "part");
            }
        }
        reader.playSilentUtterance(1, TextToSpeech.QUEUE_ADD, "last");
    }

    void silence() {
        boolean wasLoud = player != null || reading != null;
        if (player != null) {
            player.release();
            player = null;
        }
        if (reader != null) {
            reader.stop();
        }
        reading = null;
        if (wasLoud) {
            changed.run();
        }
    }

    void end() {
        silence();
        if (reader != null) {
            reader.shutdown();
            reader = null;
        }
    }

    /** A sound that is in the memory. */
    private static final class Kept extends MediaDataSource {
        private final byte[] sound;

        Kept(byte[] sound) {
            this.sound = sound;
        }

        @Override
        public int readAt(long at, byte[] into, int from, int size) {
            if (at >= sound.length) {
                return -1;
            }
            int count = (int) Math.min(size, sound.length - at);
            System.arraycopy(sound, (int) at, into, from, count);
            return count;
        }

        @Override
        public long getSize() {
            return sound.length;
        }

        @Override
        public void close() {}
    }
}
