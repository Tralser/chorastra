package io.github.tralser.chorastra;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.view.MotionEvent;
import android.view.View;
import android.widget.HorizontalScrollView;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Consumer;
import org.json.JSONArray;
import org.json.JSONObject;

/** The chat as music: a column for each question, and a note on the line of each AI that answered it. */
final class Score extends HorizontalScrollView {
    private static final float STEP = 40;
    private static final float HEIGHT = 92;

    private record Head(String provider, String state, int line) {}

    private record Column(String turn, String asked, List<Head> heads) {}

    private final Look look;
    private final Staff staff;
    private final Consumer<String> pressed;
    private final List<Column> columns = new ArrayList<>();
    private int lines = 5;
    /** The column that sounds, or -1. */
    private int sung = -1;

    Score(Context context, Look look, Consumer<String> pressed) {
        super(context);
        this.look = look;
        this.pressed = pressed;
        staff = new Staff(context);
        setHorizontalScrollBarEnabled(false);
        setFillViewport(true);
        addView(staff);
        setVisibility(GONE);
    }

    /** One answer is not music yet. */
    void show(JSONObject chat) {
        Map<String, Integer> places = new HashMap<>();
        JSONArray voices = chat.optJSONArray("voices");
        int lowest = 0;
        for (int at = 0; voices != null && at < voices.length(); at++) {
            JSONObject voice = voices.optJSONObject(at);
            places.put(voice.optString("name"), voice.optInt("line"));
            lowest = Math.max(lowest, voice.optInt("line"));
        }
        lines = Math.max(5, chat.optInt("lines"));
        int before = columns.size();
        columns.clear();
        JSONArray turns = chat.optJSONArray("turns");
        for (int at = 0; turns != null && at < turns.length(); at++) {
            JSONObject turn = turns.optJSONObject(at);
            JSONArray answers = turn.optJSONArray("answers");
            List<Head> heads = new ArrayList<>();
            for (int one = 0; one < answers.length(); one++) {
                JSONObject answer = answers.optJSONObject(one);
                // The free ones share a line until one of them has its own.
                int line = places.getOrDefault(answer.optString("provider"), places.getOrDefault("local", lowest));
                heads.add(new Head(answer.optString("provider"), answer.optString("state"), line));
            }
            columns.add(new Column(turn.optString("id"), turn.optString("asked"), heads));
        }
        setVisibility(places.isEmpty() || columns.size() < 2 ? GONE : VISIBLE);
        staff.requestLayout();
        staff.invalidate();
        if (before != columns.size()) {
            post(() -> fullScroll(FOCUS_RIGHT));
        }
    }

    /** Which one sounds, counted from the last one that is seen. */
    void sing(int fromEnd) {
        int now = fromEnd < 0 ? -1 : columns.size() - 1 - fromEnd;
        if (now != sung) {
            sung = now;
            staff.invalidate();
            if (now >= 0) {
                smoothScrollTo(look.dp(STEP) * now - getWidth() / 2, 0);
            }
        }
    }

    private final class Staff extends View {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path line = new Path();
        private float touched;

        Staff(Context context) {
            super(context);
            setOnClickListener(view -> {
                int at = (int) ((touched - first()) / look.dp(STEP) + 0.5f);
                if (at >= 0 && at < columns.size()) {
                    performHapticFeedback(android.view.HapticFeedbackConstants.CLOCK_TICK);
                    pressed.accept(columns.get(at).turn);
                }
            });
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO); // the chat below says the same
        }

        @Override
        public boolean onTouchEvent(MotionEvent event) {
            touched = event.getX();
            return super.onTouchEvent(event);
        }

        @Override
        public boolean performClick() {
            return super.performClick();
        }

        private float first() {
            return look.dp(32);
        }

        @Override
        protected void onMeasure(int width, int height) {
            int wanted = Math.round(first() * 2) + look.dp(STEP) * Math.max(0, columns.size() - 1);
            setMeasuredDimension(Math.max(MeasureSpec.getSize(width), wanted), look.dp(HEIGHT));
        }

        private float height(int row, float x) {
            float half = getWidth() / 2f;
            float away = (x - half) / half;
            return look.dp(22) + row * look.dp(HEIGHT - 42) / (lines - 1f) + look.dp(7) * away * away;
        }

        @Override
        protected void onDraw(Canvas canvas) {
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(look.density);
            paint.setColor(Look.faint(look.ink, 0.26f));
            for (int row = 0; row < lines; row++) {
                line.reset();
                line.moveTo(0, height(row, 0));
                line.quadTo(getWidth() / 2f, 2 * height(row, getWidth() / 2f) - height(row, 0), getWidth(), height(row, getWidth()));
                canvas.drawPath(line, paint);
            }
            boolean isMoving = false;
            double breath = 0.5 + 0.5 * Math.sin(android.os.SystemClock.uptimeMillis() / 1000.0 * 2.6);
            for (int at = 0; at < columns.size(); at++) {
                float x = first() + at * look.dp(STEP);
                if (at == sung) {
                    paint.setStyle(Paint.Style.FILL);
                    paint.setColor(Look.faint(look.star, 0.22f));
                    canvas.drawRoundRect(x - look.dp(14), look.dp(3), x + look.dp(14), getHeight() - look.dp(3), look.dp(7), look.dp(7), paint);
                }
                float high = Float.MAX_VALUE;
                float low = 0;
                for (Head head : columns.get(at).heads) {
                    float y = height(head.line, x);
                    if (!head.state.equals("failed")) {
                        high = Math.min(high, y);
                        low = Math.max(low, y);
                    }
                }
                if (low > 0) {
                    paint.setStrokeWidth(look.density * 1.4f);
                    paint.setColor(look.ink);
                    canvas.drawLine(x + look.dp(5.4f), Math.max(look.dp(4), high - look.dp(19)), x + look.dp(5.4f), low - look.dp(1), paint);
                }
                for (Head head : columns.get(at).heads) {
                    float y = height(head.line, x);
                    int color = look.voice(head.provider);
                    if (head.state.equals("failed")) {
                        paint.setStrokeWidth(look.density * 2);
                        paint.setColor(look.bad);
                        float arm = look.dp(4);
                        canvas.drawLine(x - arm, y - arm, x + arm, y + arm, paint);
                        canvas.drawLine(x - arm, y + arm, x + arm, y - arm, paint);
                        continue;
                    }
                    if (head.state.equals("working")) {
                        isMoving = true;
                        paint.setStyle(Paint.Style.FILL);
                        paint.setColor(Look.faint(color, (float) (0.15 + 0.2 * breath)));
                        canvas.drawCircle(x, y, look.dp(12), paint);
                    }
                    Look.drawNote(canvas, paint, x, y, look.dp(6), color);
                }
            }
            if (isMoving && Look.moves()) {
                postInvalidateDelayed(50);
            }
        }
    }
}
