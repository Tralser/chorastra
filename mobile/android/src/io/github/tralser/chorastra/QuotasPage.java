package io.github.tralser.chorastra;

import android.content.Context;
import android.graphics.Canvas;
import android.view.View;
import android.widget.LinearLayout;
import org.json.JSONArray;
import org.json.JSONObject;

/** What is left of each plan, when it comes back, and what is worth doing about it. */
final class QuotasPage extends DayPage {
    QuotasPage(Main main) {
        super(main);
        begin(heading(main.getString(R.string.quotas)));
    }

    @Override
    void draw(JSONObject day) {
        JSONArray advice = day.optJSONArray("advice");
        for (int at = 0; advice != null && at < advice.length(); at++) {
            LinearLayout row = Look.row(main);
            row.addView(look.new Note(main, look.star, false), look.small(10));
            row.addView(look.text(main, advice.optString(at), 15.5f, look.ink), look.rest());
            body.addView(row, look.wide(8, 4));
        }
        boolean isFirst = true;
        for (JSONObject voice : list(day, "voices")) {
            if (voice.optBoolean("paid")) {
                plan(voice, isFirst);
                isFirst = false;
            }
        }
        boolean isTitled = false;
        for (JSONObject voice : list(day, "voices")) {
            if (!voice.optBoolean("paid")) {
                if (!isTitled) {
                    title(R.string.free_ones);
                    isTitled = true;
                }
                free(voice);
            }
        }
    }

    private void plan(JSONObject voice, boolean isFirst) {
        LinearLayout row = Look.row(main);
        row.setGravity(android.view.Gravity.TOP);
        double left = voice.isNull("left") ? Double.NaN : voice.optDouble("left");
        LinearLayout moon = Look.column(main);
        moon.setGravity(android.view.Gravity.CENTER_HORIZONTAL);
        moon.addView(look.new Moon(main, left, 76), look.small(0));
        if (!Double.isNaN(left)) {
            moon.addView(look.strong(main, Math.round(left) + " %", 19, left <= 10 ? look.bad : look.ink),
                look.place(LinearLayout.LayoutParams.WRAP_CONTENT, 0, 0, 5, 0, 0));
        }
        row.addView(moon, look.place(LinearLayout.LayoutParams.WRAP_CONTENT, 0, 0, 2, 20, 0));
        LinearLayout words = Look.column(main);
        words.addView(look.strong(main, voice.optString("shown"), 18, look.voice(voice.optString("name"))));
        String about = voice.optString("model");
        int calls = voice.optInt("calls");
        if (calls > 0) {
            about += (about.isEmpty() ? "" : ", ") + main.getResources().getQuantityString(R.plurals.calls_today, calls, calls);
        }
        if (!about.isEmpty()) {
            words.addView(look.text(main, about, 13.5f, look.muted));
        }
        if (!voice.isNull("trouble")) {
            words.addView(look.text(main, voice.optString("trouble"), 14.5f, look.bad), look.wide(4, 0));
        }
        for (JSONObject span : list(voice, "spans")) {
            span(words, voice, span);
        }
        row.addView(words, look.rest());
        body.addView(row, look.wide(isFirst ? 16 : 26, 0));
    }

    private void span(LinearLayout words, JSONObject voice, JSONObject span) {
        LinearLayout names = Look.row(main);
        names.addView(look.text(main, span.optString("name"), 14.5f, look.ink), look.rest());
        names.addView(look.text(main, span.optInt("left") + " %", 14.5f, look.ink));
        words.addView(names, look.wide(10, 3));
        double even = span.isNull("even") ? Double.NaN : span.optDouble("even");
        words.addView(new Strip(main, span.optDouble("left"), even, look.voice(voice.optString("name"))), look.wide(0, 3));
        if (!span.isNull("back")) {
            words.addView(look.text(main, span.optString("back"), 13, look.muted));
        }
        if (!span.isNull("pace")) {
            words.addView(look.text(main, span.optString("pace"), 13, span.optBoolean("fast") ? look.bad : look.star));
        }
    }

    private void free(JSONObject voice) {
        LinearLayout row = Look.row(main);
        row.setMinimumHeight(look.dp(44));
        row.addView(look.new Note(main, look.voice(voice.optString("name")), false), look.small(12));
        row.addView(look.text(main, voice.optString("shown"), 16, voice.optBoolean("can") ? look.ink : look.muted), look.rest());
        row.addView(look.text(main, voice.optBoolean("can") ? main.getString(R.string.no_limit) : voice.optString("trouble"), 13.5f, look.muted));
        body.addView(row);
    }

    /** What is left of a window, with a mark where an even use would be. */
    private final class Strip extends View {
        private final android.graphics.Paint paint = new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG);
        private final double left;
        private final double even;
        private final int color;

        Strip(Context context, double left, double even, int color) {
            super(context);
            this.left = left;
            this.even = even;
            this.color = color;
        }

        @Override
        protected void onMeasure(int width, int height) {
            setMeasuredDimension(MeasureSpec.getSize(width), look.dp(12));
        }

        @Override
        protected void onDraw(Canvas canvas) {
            float middle = getHeight() / 2f;
            float half = look.dp(3);
            paint.setColor(look.line());
            canvas.drawRoundRect(0, middle - half, getWidth(), middle + half, half, half, paint);
            paint.setColor(left <= 10 ? look.bad : color);
            float to = (float) (getWidth() * Math.max(0, Math.min(100, left)) / 100);
            canvas.drawRoundRect(0, middle - half, Math.max(to, 2 * half), middle + half, half, half, paint);
            if (!Double.isNaN(even)) {
                float x = (float) (getWidth() * Math.max(0, Math.min(100, even)) / 100);
                paint.setColor(look.ink);
                canvas.drawRect(x - look.density, 0, x + look.density, getHeight(), paint);
            }
        }
    }
}
