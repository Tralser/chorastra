package io.github.tralser.chorastra;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.RemoteInput;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import java.util.HashMap;
import java.util.Iterator;
import java.util.Map;
import java.util.UUID;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Waits for the answers of what was asked from this phone, also with the app closed, and tells when each one is ready. Then it ends. */
public final class Watch extends Service {
    private static final String WAITS = "waits";
    private static final String READY = "ready";
    private static final int ITSELF = 1;
    /** What is written in the notice itself. */
    private static final String WRITTEN = "written";
    private static final long EVERY = 4000;
    /** A computer that is not found for this many times is not waited for any more. */
    private static final int LOST_MAX = 30;

    /** The chat that is on the screen, which needs no notice. */
    static String seen = "";

    private final Handler clock = new Handler(Looper.getMainLooper());
    private final Map<String, Waited> waited = new HashMap<>();
    private Computers computers;
    /** What was written in a notice and is on its way. */
    private int sending;

    /** A chat with something to be answered. */
    private static final class Waited {
        private final Computer computer;
        private final String project;
        private final String session;
        private final Line line;
        /** It was asked from this phone, or it was seen at work. Only the end of that is news. */
        private boolean isAwaited;
        private int lost;

        Waited(Computer computer, String project, String session, Runnable moved) {
            this.computer = computer;
            this.project = project;
            this.session = session;
            this.line = new Line(computer, moved);
        }
    }

    /** With `isAsked` false it is something that seems to be at work, as what was asked at the computer. */
    static void start(Context context, Computer computer, String project, String session, boolean isAsked) {
        context.startForegroundService(about(context, computer, project, session).putExtra("asked", isAsked));
    }

    private static Intent about(Context context, Computer computer, String project, String session) {
        return new Intent(context, Watch.class).putExtra("computer", computer.name).putExtra("project", project)
            .putExtra("session", session);
    }

    static String place(String computer, String project, String session) {
        return computer + "\n" + project + "\n" + session;
    }

    /** What a notice carries to open its chat. */
    static void open(Intent intent, Main main) {
        String name = intent.getStringExtra("computer");
        for (Computer one : main.computers.all) {
            if (one.name.equals(name)) {
                main.computers.choose(one);
                main.go(new ChatPage(main, one, intent.getStringExtra("project"), intent.getStringExtra("session"),
                    intent.getStringExtra("title")));
            }
        }
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int id) {
        NotificationManager manager = getSystemService(NotificationManager.class);
        manager.createNotificationChannel(
            new NotificationChannel(WAITS, getString(R.string.notice_waits), NotificationManager.IMPORTANCE_LOW));
        manager.createNotificationChannel(
            new NotificationChannel(READY, getString(R.string.notice_ready), NotificationManager.IMPORTANCE_DEFAULT));
        startForeground(ITSELF, waits(), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
        computers = new Computers(this);
        String name = intent == null ? null : intent.getStringExtra("computer");
        for (Computer one : computers.all) {
            if (one.name.equals(name)) {
                String project = intent.getStringExtra("project");
                String session = intent.getStringExtra("session");
                Bundle written = RemoteInput.getResultsFromIntent(intent);
                if (written != null) {
                    reply(one, project, session, String.valueOf(written.getCharSequence(WRITTEN)).strip());
                } else {
                    await(one, project, session, intent.getBooleanExtra("asked", false));
                }
            }
        }
        clock.removeCallbacksAndMessages(null);
        look();
        return START_NOT_STICKY;
    }

    private Notification waits() {
        PendingIntent open = PendingIntent.getActivity(this, 0, new Intent(this, Main.class), PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(this, WAITS).setSmallIcon(R.drawable.notice).setContentTitle(getString(R.string.notice_waiting))
            .setContentIntent(open).setOngoing(true).build();
    }

    private void await(Computer computer, String project, String session, boolean isAsked) {
        String place = place(computer.name, project, session);
        waited.computeIfAbsent(place, key -> new Waited(computer, project, session, () -> {})).isAwaited |= isAsked;
    }

    /** What was written in a notice goes to its chat, without opening the app. */
    private void reply(Computer computer, String project, String session, String text) {
        String place = place(computer.name, project, session);
        NotificationManager manager = getSystemService(NotificationManager.class);
        Line line = new Line(computer, () -> {});
        JSONObject asked = Main.asked("ask");
        try {
            asked.put("project", project).put("session", session).put("text", text).put("number", UUID.randomUUID().toString())
                .put("to", new JSONArray());
        } catch (JSONException impossible) {
            throw new IllegalStateException(impossible);
        }
        sending++;
        line.ask(asked, answer -> {
            sending--;
            line.close();
            if (answer != null && answer.has("session")) {
                manager.cancel(place, 2);
                await(computer, project, session, true);
            } else {
                // It has to be seen before it goes out, or it did not arrive. What was written is not lost.
                String why = answer != null && answer.has("error") ? answer.optString("error") : getString(R.string.notice_not_sent);
                tell(place, new Waited(computer, project, session, () -> {}), text, why, text);
            }
            endOrGo();
        });
    }

    private void endOrGo() {
        clock.removeCallbacksAndMessages(null);
        if (!waited.isEmpty()) {
            look();
        } else if (sending == 0) {
            stopSelf();
        }
    }

    private void look() {
        if (waited.isEmpty()) {
            endOrGo();
            return;
        }
        for (Map.Entry<String, Waited> one : Map.copyOf(waited).entrySet()) {
            Waited chat = one.getValue();
            JSONObject asked = Main.asked("chat");
            try {
                asked.put("project", chat.project).put("session", chat.session);
            } catch (JSONException impossible) {
                throw new IllegalStateException(impossible);
            }
            chat.line.ask(asked, answer -> {
                if (waited.get(one.getKey()) != chat) {
                    return;
                }
                boolean isLost = answer == null && ++chat.lost >= LOST_MAX;
                JSONArray turns = answer == null ? null : answer.optJSONArray("turns");
                JSONObject last = turns == null || turns.length() == 0 ? null : turns.optJSONObject(turns.length() - 1);
                boolean isReady = last != null && !ChatPage.isWorking(last);
                chat.lost = answer == null ? chat.lost : 0;
                if (isReady && chat.isAwaited && !one.getKey().equals(seen)) {
                    tell(one.getKey(), chat, last);
                }
                chat.isAwaited |= last != null && !isReady;
                if (isReady || isLost) {
                    waited.remove(one.getKey());
                    chat.line.close();
                    if (waited.isEmpty()) {
                        endOrGo();
                    }
                }
            });
        }
        clock.postDelayed(this::look, EVERY);
    }

    private void tell(String place, Waited chat, JSONObject turn) {
        String asked = turn.optString("asked");
        JSONArray answers = turn.optJSONArray("answers");
        JSONObject answer = answers.length() == 0 ? new JSONObject() : answers.optJSONObject(0);
        String said = answer.optString("said");
        said = said.isBlank() ? answer.optString("ending") : Prose.plain(said);
        String title = answers.length() > 1 ? getString(R.string.notice_several, answers.length()) : answer.optString("who");
        tell(place, chat, title, said, asked);
    }

    /** On the lock screen it only says that there is an answer, and not which. To write from there, the phone has to be opened. */
    private void tell(String place, Waited chat, String title, String said, String asked) {
        Intent open = new Intent(this, Main.class).setAction(place).putExtra("computer", chat.computer.name)
            .putExtra("project", chat.project).putExtra("session", chat.session).putExtra("title", asked);
        PendingIntent pressed = PendingIntent.getActivity(this, place.hashCode(), open, PendingIntent.FLAG_IMMUTABLE);
        // Android puts what is written into this one, so it cannot be a fixed one. It can only go to this service.
        PendingIntent sent = PendingIntent.getForegroundService(this, place.hashCode(),
            about(this, chat.computer, chat.project, chat.session).setAction(place),
            PendingIntent.FLAG_MUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification.Action write = new Notification.Action.Builder(null, getString(R.string.notice_reply), sent)
            .addRemoteInput(new RemoteInput.Builder(WRITTEN).setLabel(getString(R.string.ask_hint)).build())
            .setAuthenticationRequired(true).build();
        Notification closed = new Notification.Builder(this, READY).setSmallIcon(R.drawable.notice)
            .setContentTitle(getString(R.string.notice_one)).build();
        String shown = said.length() > 600 ? said.substring(0, 600) : said;
        Notification notice = new Notification.Builder(this, READY).setSmallIcon(R.drawable.notice).setContentTitle(title)
            .setContentText(shown).setStyle(new Notification.BigTextStyle().bigText(shown)).setSubText(chat.computer.called)
            .setContentIntent(pressed).addAction(write).setAutoCancel(true).setVisibility(Notification.VISIBILITY_PRIVATE).setPublicVersion(closed).build();
        getSystemService(NotificationManager.class).notify(place, 2, notice);
    }

    /** Android gives a limited time each day to this kind of work. */
    @Override
    public void onTimeout(int id, int type) {
        stopSelf();
    }

    @Override
    public void onDestroy() {
        clock.removeCallbacksAndMessages(null);
        Iterator<Waited> all = waited.values().iterator();
        while (all.hasNext()) {
            all.next().line.close();
            all.remove();
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
