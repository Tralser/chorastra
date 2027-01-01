package io.github.tralser.chorastra;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.Typeface;
import android.view.View;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import org.json.JSONArray;
import org.json.JSONObject;

/** The last two weeks as music: who answered each day, and how much each one did. */
final class Week extends View {
    private static final int LINES = 5;

    private final Look look;
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path line = new Path();
    /** What is written under a day, and how many times each AI answered in it. */
    private final List<Map.Entry<String, Map<String, Integer>>> days = new ArrayList<>();
    private final List<String> names;
    private final Map<String, String> shown = new TreeMap<>();
    private final String today;

    private Week(Context context, Look look, JSONArray told, JSONArray voices) {
        super(context);
        this.look = look;
        today = context.getString(R.string.today);
        Map<String, Integer> sums = new TreeMap<>();
        for (int at = 0; at < told.length(); at++) {
            JSONObject day = told.optJSONObject(at);
            JSONArray sung = day.optJSONArray("voices");
            Map<String, Integer> counts = new TreeMap<>();
            for (int one = 0; sung != null && one < sung.length(); one++) {
                String name = sung.optJSONArray(one).optString(0);
                counts.put(name, sung.optJSONArray(one).optInt(1));
                sums.merge(name, sung.optJSONArray(one).optInt(1), Integer::sum);
            }
            days.add(Map.entry(day.optString("day"), counts));
        }
        for (int at = 0; voices != null && at < voices.length(); at++) {
            shown.put(voices.optJSONObject(at).optString("name"), voices.optJSONObject(at).optString("shown"));
        }
        names = sums.entrySet().stream().sorted((one, other) -> other.getValue() - one.getValue()).limit(LINES).map(Map.Entry::getKey).toList();
        StringBuilder said = new StringBuilder();
        names.forEach(name -> said.append(shown.getOrDefault(name, name)).append(' ').append(sums.get(name)).append(". "));
        setContentDescription(said);
    }

    /** Null while nobody has answered anything. */
    static Week of(Context context, Look look, JSONObject day) {
        JSONArray days = day.optJSONArray("days");
        if (days == null || days.length() < 2) {
            return null;
        }
        Week week = new Week(context, look, days, day.optJSONArray("voices"));
        return week.names.isEmpty() ? null : week;
    }

    @Override
    protected void onMeasure(int width, int height) {
        setMeasuredDimension(MeasureSpec.getSize(width), look.dp(168));
    }

    private float height(int row, float x) {
        float half = getWidth() / 2f;
        float away = (x - half) / half;
        return look.dp(28) + row * look.dp(24) + look.dp(8) * away * away;
    }

    @Override
    protected void onDraw(Canvas canvas) {
        float left = look.dp(74);
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(look.density);
        paint.setColor(Look.faint(look.ink, 0.3f));
        for (int row = 0; row < LINES; row++) {
            line.reset();
            for (int part = 0; part <= 24; part++) {
                float x = left + (getWidth() - left) * part / 24;
                if (part == 0) {
                    line.moveTo(x, height(row, x));
                } else {
                    line.lineTo(x, height(row, x));
                }
            }
            canvas.drawPath(line, paint);
        }
        paint.setStyle(Paint.Style.FILL);
        paint.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        paint.setTextSize(look.dp(13));
        paint.setTextAlign(Paint.Align.RIGHT);
        for (int at = 0; at < names.size(); at++) {
            paint.setColor(look.voice(names.get(at)));
            String name = shown.getOrDefault(names.get(at), names.get(at));
            canvas.drawText(name.length() > 9 ? name.substring(0, 8) + "…" : name, left - look.dp(8), height(rowOf(at), left) + look.dp(4), paint);
        }
        float step = (getWidth() - left - look.dp(26)) / (days.size() - 1);
        for (int at = 0; at < days.size(); at++) {
            day(canvas, at, left + look.dp(12) + at * step);
        }
        paint.setTypeface(Typeface.DEFAULT);
    }

    private void day(Canvas canvas, int at, float x) {
        Map<String, Integer> counts = days.get(at).getValue();
        float high = Float.MAX_VALUE;
        float low = 0;
        for (int voice = 0; voice < names.size(); voice++) {
            if (counts.containsKey(names.get(voice))) {
                high = Math.min(high, height(rowOf(voice), x));
                low = Math.max(low, height(rowOf(voice), x));
            }
        }
        if (low > 0) {
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(look.density * 1.4f);
            paint.setColor(look.ink);
            canvas.drawLine(x + look.dp(5), high - look.dp(20), x + look.dp(5), low - look.dp(1), paint);
        }
        for (int voice = 0; voice < names.size(); voice++) {
            if (counts.containsKey(names.get(voice))) {
                Look.drawNote(canvas, paint, x, height(rowOf(voice), x), look.dp(5.5f), look.voice(names.get(voice)));
            }
        }
        boolean isNow = at + 1 == days.size();
        if (isNow || at % 4 == 0 && at + 3 < days.size()) {
            paint.setStyle(Paint.Style.FILL);
            paint.setTypeface(Typeface.DEFAULT);
            paint.setTextSize(look.dp(12));
            paint.setTextAlign(isNow ? Paint.Align.RIGHT : Paint.Align.CENTER);
            paint.setColor(isNow ? look.ink : look.muted);
            canvas.drawText(isNow ? today : days.get(at).getKey(), isNow ? getWidth() - look.dp(2) : x, getHeight() - look.dp(6), paint);
        }
    }

    /** Few voices are spread over the lines. */
    private int rowOf(int voice) {
        return names.size() < 2 ? 2 : Math.round(voice * (LINES - 1f) / (names.size() - 1));
    }
}
