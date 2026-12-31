package io.github.tralser.chorastra;

import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicInteger;
import org.json.JSONException;
import org.json.JSONObject;

/** The line with one computer. It asks one thing after another in a thread of its own, and answers in the one of the screen. */
final class Line {
    /** What comes back: the answer, or nothing when the computer could not be found. */
    interface Heard {
        void hear(JSONObject answer);
    }

    private static final int REACH = 2500;
    private static final int PATIENCE = 30_000;
    private static final Handler SCREEN = new Handler(Looper.getMainLooper());

    final Computer computer;
    private final Runnable moved;
    private final ExecutorService thread = Executors.newSingleThreadExecutor();
    private Channel channel;

    /** {@code moved} is told when the computer was found somewhere else, to remember it. */
    Line(Computer computer, Runnable moved) {
        this.computer = computer;
        this.moved = moved;
    }

    void ask(JSONObject asked, Heard heard) {
        if (thread.isShutdown()) {
            return;
        }
        byte[] said = asked.toString().getBytes(StandardCharsets.UTF_8);
        thread.execute(() -> {
            JSONObject answer = answer(said);
            SCREEN.post(() -> heard.hear(answer));
        });
    }

    void close() {
        thread.execute(this::hangUp);
        thread.shutdown();
    }

    private JSONObject answer(byte[] said) {
        // A line that was quiet for a while may have been cut without anybody saying so.
        for (int left = channel == null ? 1 : 2; left > 0; left--) {
            try {
                if (channel == null) {
                    channel = call();
                }
                JSONObject answer = new JSONObject(new String(channel.ask(said, PATIENCE), StandardCharsets.UTF_8));
                if (computer.isNow(answer.optJSONArray("addresses"))) {
                    SCREEN.post(moved);
                }
                return answer;
            } catch (IOException | GeneralSecurityException | JSONException | RuntimeException error) {
                hangUp();
            }
        }
        return null;
    }

    private void hangUp() {
        if (channel != null) {
            channel.close();
            channel = null;
        }
    }

    /** Look in every place at once, because from another network some of them never answer. The first one that has the key wins. */
    private Channel call() throws IOException {
        List<String> places = new ArrayList<>(computer.addresses);
        places.add(computer.name + ".local"); // its network may have given it another number
        CompletableFuture<Channel> first = new CompletableFuture<>();
        AtomicInteger left = new AtomicInteger(places.size());
        for (String place : places) {
            new Thread(() -> {
                try {
                    Channel found = new Channel(place, computer.port, computer.key, REACH);
                    try {
                        found.ask("{\"do\":\"here\"}".getBytes(StandardCharsets.UTF_8), 2 * REACH); // only who has the key can answer this
                        if (first.complete(found)) {
                            if (!place.endsWith(".local") && computer.found(place)) {
                                SCREEN.post(moved);
                            }
                            return;
                        }
                    } finally {
                        if (first.getNow(null) != found) {
                            found.close();
                        }
                    }
                } catch (IOException | GeneralSecurityException | RuntimeException notHere) {
                    // Perhaps in another one.
                }
                if (left.decrementAndGet() == 0) {
                    first.completeExceptionally(new IOException());
                }
            }).start();
        }
        try {
            return first.join();
        } catch (CompletionException nowhere) {
            throw new IOException(nowhere);
        }
    }

    /** Use the code of the screen to get a key of its own. It answers null if it could not. */
    static void connect(Invite invite, String phone, java.util.function.Consumer<Computer> done) {
        new Thread(() -> {
            Computer computer = null;
            for (String place : invite.addresses) {
                try (Channel channel = new Channel(place, invite.port, Channel.keyOf(invite.secret), REACH)) {
                    byte[] asked = new JSONObject().put("do", "connect").put("name", phone).toString().getBytes(StandardCharsets.UTF_8);
                    JSONObject told = new JSONObject(new String(channel.ask(asked, PATIENCE), StandardCharsets.UTF_8));
                    byte[] key = Channel.fromHex(told.getString("key"));
                    computer = new Computer(told.getString("computer"), key, invite.port, invite.addresses);
                    computer.found(place);
                    break;
                } catch (IOException | GeneralSecurityException | JSONException | RuntimeException notHere) {
                    // Perhaps in the next one.
                }
            }
            Computer found = computer;
            SCREEN.post(() -> done.accept(found));
        }).start();
    }

    /** What the code of the screen says: where the computer is, and a secret that serves once. */
    static final class Invite {
        final List<String> addresses;
        final int port;
        final byte[] secret;

        private Invite(List<String> addresses, int port, byte[] secret) {
            this.addresses = addresses;
            this.port = port;
            this.secret = secret;
        }

        /** Null for any other code. */
        static Invite of(String text) {
            Uri link = text == null ? Uri.EMPTY : Uri.parse(text);
            List<String> parts = link.getPathSegments();
            if (!"chorastra".equals(link.getScheme()) || link.getAuthority() == null || parts.size() != 2) {
                return null;
            }
            List<String> addresses = Arrays.asList(link.getAuthority().split("-"));
            for (String address : addresses) {
                if (!address.matches("[0-9]{1,3}([.][0-9]{1,3}){3}")) {
                    return null;
                }
            }
            try {
                int port = Integer.parseInt(parts.get(0));
                byte[] secret = Channel.fromHex(parts.get(1));
                return port > 0 && port < 65536 && secret.length == 16 ? new Invite(addresses, port, secret) : null;
            } catch (IllegalArgumentException wrong) {
                return null;
            }
        }
    }
}
