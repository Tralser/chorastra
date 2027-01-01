package io.github.tralser.chorastra;

import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.res.ColorStateList;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.view.View;
import android.widget.RemoteViews;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** The moons on the first screen of the phone, with a place to ask. It has no word of any chat. */
public final class Widget extends AppWidgetProvider {
    private static final String KEPT = "widget";
    private static final int[] MOONS = {R.id.moon1, R.id.moon2, R.id.moon3};
    private static final int[] LEFT = {R.id.left1, R.id.left2, R.id.left3};
    private static final int[] NAMES = {R.id.name1, R.id.name2, R.id.name3};

    /** What the app knows goes to the widget too. */
    static void show(Context context, Computer computer, JSONObject day) {
        JSONArray moons = new JSONArray();
        for (JSONObject voice : DayPage.list(day, "voices")) {
            if (!voice.isNull("left") && moons.length() < MOONS.length) {
                JSONObject moon = Main.with(new JSONObject(), "shown", voice.optString("shown"));
                Main.with(moon, "name", voice.optString("name"));
                moons.put(Main.with(moon, "left", voice.optInt("left")));
            }
        }
        JSONArray waiting = day.optJSONArray("waiting");
        JSONObject next = Main.with(Main.with(new JSONObject(), "moons", moons), "waiting", waiting == null ? 0 : waiting.length());
        Main.with(next, "computer", computer.name);
        SharedPreferences kept = context.getSharedPreferences(KEPT, Context.MODE_PRIVATE);
        String now = next + Look.sky(context);
        if (!now.equals(kept.getString("drawn", ""))) {
            kept.edit().putString("day", next.toString()).putString("drawn", now).apply();
            drawAll(context);
        }
    }

    private static void drawAll(Context context) {
        AppWidgetManager manager = AppWidgetManager.getInstance(context);
        int[] all = manager == null ? new int[0] : manager.getAppWidgetIds(new ComponentName(context, Widget.class));
        if (all.length > 0) {
            manager.updateAppWidget(all, draw(context));
        }
    }

    private static RemoteViews draw(Context context) {
        Look look = new Look(context);
        RemoteViews views = new RemoteViews(context.getPackageName(), R.layout.widget);
        JSONObject day = new JSONObject();
        try {
            day = new JSONObject(context.getSharedPreferences(KEPT, Context.MODE_PRIVATE).getString("day", "{}"));
        } catch (JSONException empty) {
            // It is drawn without moons until the app knows them.
        }
        java.util.List<JSONObject> moons = DayPage.list(day, "moons");
        for (int at = 0; at < MOONS.length; at++) {
            boolean isThere = at < moons.size();
            int seen = isThere ? View.VISIBLE : View.GONE;
            views.setViewVisibility(MOONS[at], seen);
            views.setViewVisibility(LEFT[at], seen);
            views.setViewVisibility(NAMES[at], seen);
            if (isThere) {
                JSONObject moon = moons.get(at);
                views.setImageViewBitmap(MOONS[at], moon(look, moon.optInt("left")));
                views.setTextViewText(LEFT[at], moon.optInt("left") + " %");
                views.setTextColor(LEFT[at], look.ink);
                views.setTextViewText(NAMES[at], moon.optString("shown"));
                views.setTextColor(NAMES[at], look.voice(moon.optString("name")));
            }
        }
        int waiting = day.optInt("waiting");
        views.setTextViewText(R.id.ask, waiting == 0 ? context.getString(R.string.ask_hint)
            : context.getResources().getQuantityString(R.plurals.waiting_count, waiting, waiting));
        views.setTextColor(R.id.ask, waiting == 0 ? look.muted : look.star);
        views.setColorStateList(R.id.whole, "setBackgroundTintList", ColorStateList.valueOf(look.ground));
        views.setColorStateList(R.id.ask, "setBackgroundTintList", ColorStateList.valueOf(look.side));
        views.setOnClickPendingIntent(R.id.whole, to(context, Main.Section.QUOTAS));
        views.setOnClickPendingIntent(R.id.ask, to(context, waiting == 0 ? Main.Section.ASK : Main.Section.TODAY));
        return views;
    }

    private static Bitmap moon(Look look, int left) {
        int size = look.dp(44);
        Bitmap drawn = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888);
        look.drawMoon(new Canvas(drawn), new Paint(Paint.ANTI_ALIAS_FLAG), size / 2f, size / 2f, size / 2f - look.dp(1), left);
        return drawn;
    }

    private static PendingIntent to(Context context, Main.Section section) {
        Intent open = new Intent(context, Main.class).setAction("widget " + section).putExtra("section", section.name());
        return PendingIntent.getActivity(context, section.ordinal(), open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    static boolean canPin(Context context) {
        AppWidgetManager manager = AppWidgetManager.getInstance(context);
        return manager != null && manager.isRequestPinAppWidgetSupported();
    }

    static void pin(Context context) {
        AppWidgetManager.getInstance(context).requestPinAppWidget(new ComponentName(context, Widget.class), null, null);
    }

    /** Android calls now and then: the last computer is asked once, and what is known stays if it does not answer. */
    @Override
    public void onUpdate(Context context, AppWidgetManager manager, int[] ids) {
        manager.updateAppWidget(ids, draw(context));
        Computer computer = new Computers(context).now();
        if (computer == null) {
            return;
        }
        PendingResult working = goAsync();
        Line line = new Line(computer, () -> {});
        line.ask(Main.asked("today"), day -> {
            if (day != null && day.has("chats")) {
                show(context, computer, day);
            }
            line.close();
            working.finish();
        });
    }
}
