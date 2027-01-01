package io.github.tralser.chorastra;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.Typeface;
import android.os.SystemClock;
import android.view.View;
import java.util.ArrayList;
import java.util.List;
import java.util.Random;
import org.json.JSONArray;
import org.json.JSONObject;

/** The first thing that is seen: the staff bent like the path of the stars, with the moon of each plan on its line. */
final class Sky extends View {
    private static final int LINES = 5;
    private static final int STARS = 46;
    /** The line of each moon, so that they rise and fall. */
    private static final int[] HEIGHTS = {3, 1, 2, 0};

    private record Moon(String name, String shown, double left, boolean isWorking) {}

    private final Look look;
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path line = new Path();
    private final List<Moon> moons = new ArrayList<>();
    private final float[] stars = new float[STARS * 3];

    Sky(Context context, Look look) {
        super(context);
        this.look = look;
        Random random = new Random(1619); // the year of the Harmonices Mundi
        for (int at = 0; at < stars.length; at++) {
            stars[at] = random.nextFloat();
        }
    }

    /** The plans whose quota is known, and who is at work. */
    void show(JSONObject day) {
        moons.clear();
        JSONArray voices = day.optJSONArray("voices");
        JSONArray working = day.optJSONArray("working");
        List<String> said = new ArrayList<>();
        for (int at = 0; voices != null && at < voices.length() && moons.size() < HEIGHTS.length; at++) {
            JSONObject voice = voices.optJSONObject(at);
            if (voice.isNull("left")) {
                continue;
            }
            boolean isWorking = false;
            for (int one = 0; working != null && one < working.length(); one++) {
                isWorking |= working.optJSONObject(one).optString("who").equals(voice.optString("name"));
            }
            moons.add(new Moon(voice.optString("name"), voice.optString("shown"), voice.optDouble("left"), isWorking));
            said.add(voice.optString("shown") + " " + voice.optInt("left") + " %");
        }
        setContentDescription(String.join(", ", said));
        setVisibility(moons.isEmpty() ? GONE : VISIBLE);
        invalidate();
    }

    @Override
    protected void onMeasure(int width, int height) {
        setMeasuredDimension(MeasureSpec.getSize(width), look.dp(158));
    }

    /** The staff is a piece of sky: its lines bow. */
    private float height(int row, float x) {
        float half = getWidth() / 2f;
        float away = (x - half) / half;
        return look.dp(26) + row * look.dp(25) + look.dp(13) * away * away;
    }

    @Override
    protected void onDraw(Canvas canvas) {
        boolean isStill = !Look.moves();
        double time = isStill ? 0 : SystemClock.uptimeMillis() / 1000.0;
        paint.setStyle(Paint.Style.FILL);
        for (int at = 0; at < STARS; at++) {
            double breath = 0.5 + 0.5 * Math.sin(time * (0.5 + stars[at * 3 + 2]) + at);
            paint.setColor(Look.faint(look.muted, (float) (0.12 + 0.42 * breath * stars[at * 3 + 2])));
            canvas.drawCircle(stars[at * 3] * getWidth(), stars[at * 3 + 1] * getHeight(), look.dp(0.6f + stars[at * 3 + 2]), paint);
        }
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(look.density);
        paint.setColor(Look.faint(look.ink, 0.26f));
        for (int row = 0; row < LINES; row++) {
            line.reset();
            line.moveTo(0, height(row, 0));
            line.quadTo(getWidth() / 2f, 2 * height(row, getWidth() / 2f) - height(row, 0), getWidth(), height(row, getWidth()));
            canvas.drawPath(line, paint);
        }
        float room = (getWidth() - look.dp(20)) / (float) Math.max(1, moons.size());
        for (int at = 0; at < moons.size(); at++) {
            moon(canvas, moons.get(at), look.dp(20) + room * at, HEIGHTS[at], room, time + at * 1.7);
        }
        if (!isStill) {
            postInvalidateDelayed(50);
        }
    }

    private void moon(Canvas canvas, Moon moon, float from, int row, float room, double time) {
        float radius = look.dp(moons.size() > 3 ? 15 : 19);
        float x = from + radius;
        float y = height(row, x) + (float) Math.sin(time * 0.7) * look.dp(1.6f);
        paint.setStyle(Paint.Style.FILL);
        // The lines stop before the moon and what is written beside it.
        paint.setColor(look.ground);
        paint.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        paint.setTextSize(look.dp(14));
        String shown = moon.shown;
        float left = x + radius + look.dp(8);
        while (shown.length() > 3 && paint.measureText(shown) > from + room - left - look.dp(6)) {
            shown = shown.substring(0, shown.length() - 1);
        }
        float wide = Math.max(paint.measureText(shown), look.dp(38));
        canvas.drawRoundRect(x - radius - look.dp(4), y - radius - look.dp(3), left + wide + look.dp(6), y + radius + look.dp(3), radius, radius, paint);
        if (moon.isWorking) {
            paint.setColor(Look.faint(look.voice(moon.name), (float) (0.25 + 0.15 * Math.sin(time * 2.6))));
            canvas.drawCircle(x, y, radius + look.dp(5), paint);
        }
        look.drawMoon(canvas, paint, x, y, radius, moon.left);
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(look.voice(moon.name));
        canvas.drawText(shown, left, y - look.dp(2), paint);
        paint.setTypeface(Typeface.DEFAULT);
        paint.setColor(moon.left <= 10 ? look.bad : look.ink);
        canvas.drawText(Math.round(moon.left) + " %", left, y + look.dp(14), paint);
    }
}
