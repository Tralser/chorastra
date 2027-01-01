package io.github.tralser.chorastra;

import android.content.Context;
import android.content.res.ColorStateList;
import android.content.res.Configuration;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.text.InputType;
import android.view.HapticFeedbackConstants;
import android.view.View;
import android.view.ViewGroup;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;

/** The same skies as the window of the computer: the cyanotype at night, the glass plate by day, and the brass of the orrery. */
final class Look {
    static final String AUTO = "";
    static final String CYANOTYPE = "cyanotype";
    static final String DAYLIGHT = "daylight";
    static final String BRASS = "brass";
    private static final String KEPT = "look";
    private static final String SKY = "sky";
    /** Under this, a quota has to be cared for. */
    private static final double LOW = 10;

    final int ground;
    final int side;
    final int surface;
    final int ink;
    final int muted;
    final int star;
    final int ok;
    final int bad;
    final int accent;
    final int onAccent;
    final int moon;
    final int shade;
    final int[] voices;
    final boolean isLight;
    final float density;

    Look(Context context) {
        String chosen = sky(context);
        int night = context.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        String sky = !chosen.isEmpty() ? chosen : night == Configuration.UI_MODE_NIGHT_NO ? DAYLIGHT : CYANOTYPE;
        int[] colors = switch (sky) {
            case DAYLIGHT -> new int[] {0xe3ebea, 0xd3dfdf, 0xf3f7f5, 0x0f3047, 0x3b5a6c, 0x8a4b00, 0x22692f, 0xab1f3a, 0x0f3047, 0xf3f7f5,
                0xfffef6, 0x2d5067, 0x9f3f0a, 0x006b60, 0x3f4bbd, 0x8a5312, 0x586300};
            case BRASS -> new int[] {0x0b1121, 0x080c17, 0x131d35, 0xe8e1d2, 0xb3a68a, 0xf0b046, 0x9cc98a, 0xee8573, 0xd3ae66, 0x1b1407,
                0xf0dcae, 0x22283a, 0xf0b046, 0x5ad2c6, 0x9dbcf0, 0xe3c48b, 0x9cc98a};
            default -> new int[] {0x11364f, 0x0c2b41, 0x194460, 0xf1f4ea, 0xb3cad4, 0xffe07a, 0xa5e394, 0xff97a0, 0xf1f4ea, 0x0c2b41,
                0xf7f6e6, 0x0a2536, 0xffb07c, 0x6fe0cf, 0xb4c0ff, 0xffd2a6, 0xd3e27d};
        };
        for (int at = 0; at < colors.length; at++) {
            colors[at] |= 0xff000000;
        }
        isLight = sky.equals(DAYLIGHT);
        density = context.getResources().getDisplayMetrics().density;
        ground = colors[0];
        side = colors[1];
        surface = colors[2];
        ink = colors[3];
        muted = colors[4];
        star = colors[5];
        ok = colors[6];
        bad = colors[7];
        accent = colors[8];
        onAccent = colors[9];
        moon = colors[10];
        shade = colors[11];
        voices = java.util.Arrays.copyOfRange(colors, 12, 17);
    }

    /** The sky that the user chose, or empty for the one of the phone. */
    static String sky(Context context) {
        return context.getSharedPreferences(KEPT, Context.MODE_PRIVATE).getString(SKY, AUTO);
    }

    static void choose(Context context, String sky) {
        context.getSharedPreferences(KEPT, Context.MODE_PRIVATE).edit().putString(SKY, sky).apply();
    }

    int dp(float size) {
        return Math.round(size * density);
    }

    /** Each AI has the color that it has on the computer. */
    int voice(String name) {
        return voices[switch (name) {
            case "claude" -> 0;
            case "codex" -> 1;
            case "agy" -> 2;
            case "agy-claude" -> 3;
            default -> 4;
        }];
    }

    int line() {
        return faint(ink, 0.2f);
    }

    static int faint(int color, float strength) {
        return Color.argb(Math.round(255 * strength), Color.red(color), Color.green(color), Color.blue(color));
    }

    TextView text(Context context, CharSequence said, float size, int color) {
        TextView view = new TextView(context);
        view.setText(said);
        view.setTextSize(size);
        view.setTextColor(color);
        view.setLineSpacing(0, 1.12f);
        return view;
    }

    TextView strong(Context context, CharSequence said, float size, int color) {
        TextView view = text(context, said, size, color);
        view.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        return view;
    }

    TextView title(Context context, CharSequence said, float size) {
        TextView view = text(context, said, size, ink);
        view.setTypeface(Typeface.create("serif", Typeface.ITALIC));
        view.setAccessibilityHeading(true);
        return view;
    }

    /** Something to press: with the color of the accent, or only its edge. */
    TextView pill(Context context, CharSequence said, boolean isFull, View.OnClickListener pressed) {
        TextView view = strong(context, said, 15, isFull ? onAccent : ink);
        view.setGravity(android.view.Gravity.CENTER);
        view.setMinHeight(dp(44));
        view.setPadding(dp(18), dp(8), dp(18), dp(8));
        view.setBackground(plate(isFull ? accent : Color.TRANSPARENT, isFull ? 0 : line(), 22));
        press(view, pressed);
        return view;
    }

    /** A small one, among others of its kind. */
    TextView chip(Context context, CharSequence said, boolean isChosen, View.OnClickListener pressed) {
        TextView view = pill(context, said, isChosen, pressed);
        view.setTextSize(14);
        view.setMinHeight(dp(38));
        view.setPadding(dp(14), dp(5), dp(14), dp(5));
        view.setSelected(isChosen);
        return view;
    }

    /** Where something is written. */
    EditText field(Context context) {
        EditText view = new EditText(context);
        view.setHintTextColor(muted);
        view.setTextColor(ink);
        view.setTextSize(17);
        view.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        view.setBackground(plate(isLight ? surface : ground, line(), 20));
        view.setPadding(dp(16), dp(11), dp(16), dp(11));
        return view;
    }

    /** A sign to press. What it does is said by whoever reads the screen aloud. */
    Sign sign(Context context, Icon icon, int color, CharSequence does, View.OnClickListener pressed) {
        Sign view = new Sign(context, icon, color, 22, 48);
        view.setContentDescription(does);
        view.setTooltipText(does);
        view.setBackground(plate(Color.TRANSPARENT, 0, 24));
        press(view, pressed);
        return view;
    }

    static void press(View view, View.OnClickListener pressed) {
        view.setOnClickListener(target -> {
            target.performHapticFeedback(HapticFeedbackConstants.CONTEXT_CLICK);
            pressed.onClick(target);
        });
        view.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View host, android.view.accessibility.AccessibilityNodeInfo info) {
                super.onInitializeAccessibilityNodeInfo(host, info);
                info.setClassName("android.widget.Button");
            }
        });
    }

    Drawable plate(int fill, int edge, float round) {
        GradientDrawable shape = new GradientDrawable();
        shape.setColor(fill);
        shape.setCornerRadius(dp(round));
        if (edge != 0) {
            shape.setStroke(Math.max(1, dp(1)), edge);
        }
        GradientDrawable mask = new GradientDrawable();
        mask.setColor(Color.WHITE);
        mask.setCornerRadius(dp(round));
        return new RippleDrawable(ColorStateList.valueOf(line()), shape, mask);
    }

    /** Something apart from the rest, with room around what it has. */
    LinearLayout card(Context context) {
        LinearLayout view = column(context);
        view.setBackground(plate(surface, 0, 18));
        view.setPadding(dp(16), dp(13), dp(16), dp(14));
        return view;
    }

    static LinearLayout column(Context context) {
        LinearLayout view = new LinearLayout(context);
        view.setOrientation(LinearLayout.VERTICAL);
        return view;
    }

    static LinearLayout row(Context context) {
        LinearLayout view = new LinearLayout(context);
        view.setGravity(android.view.Gravity.CENTER_VERTICAL);
        return view;
    }

    LinearLayout.LayoutParams place(int width, float weight, float left, float top, float right, float bottom) {
        LinearLayout.LayoutParams place = new LinearLayout.LayoutParams(width, ViewGroup.LayoutParams.WRAP_CONTENT, weight);
        place.setMargins(dp(left), dp(top), dp(right), dp(bottom));
        return place;
    }

    LinearLayout.LayoutParams wide(float top, float bottom) {
        return place(ViewGroup.LayoutParams.MATCH_PARENT, 0, 0, top, 0, bottom);
    }

    LinearLayout.LayoutParams rest() {
        return place(0, 1, 0, 0, 0, 0);
    }

    LinearLayout.LayoutParams small(float right) {
        return place(ViewGroup.LayoutParams.WRAP_CONTENT, 0, 0, 0, right, 0);
    }

    static boolean moves() {
        return android.animation.ValueAnimator.areAnimatorsEnabled();
    }

    /** What is left of a quota, as a moon that wanes. Without a figure it is a ring of dots. */
    void drawMoon(Canvas canvas, Paint paint, float x, float y, float radius, double left) {
        if (Double.isNaN(left)) {
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(muted);
            int dots = Math.max(8, Math.round(radius / density * 6.28f / 5.6f));
            for (int dot = 0; dot < dots; dot++) {
                double way = dot * 2 * Math.PI / dots;
                canvas.drawCircle(x + (float) Math.cos(way) * radius, y + (float) Math.sin(way) * radius, density, paint);
            }
            return;
        }
        float part = (float) Math.max(0, Math.min(1, left / 100));
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(shade);
        canvas.drawCircle(x, y, radius, paint);
        if (part > 0) {
            float across = Math.abs(2 * part - 1) * radius;
            Path lit = new Path();
            lit.arcTo(new RectF(x - radius, y - radius, x + radius, y + radius), 90, 180);
            lit.arcTo(new RectF(x - across, y - radius, x + across, y + radius), 270, part > 0.5f ? 180 : -180);
            lit.close();
            paint.setColor(left <= LOW ? bad : moon);
            canvas.drawPath(lit, paint);
        }
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(density);
        paint.setColor(faint(ink, 0.36f));
        canvas.drawCircle(x, y, radius, paint);
    }

    /** The mark: a ring, its heart, and the moon that interrupts it. */
    void drawMark(Canvas canvas, Paint paint, float x, float y, float radius) {
        paint.setColor(ink);
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeCap(Paint.Cap.BUTT);
        paint.setStrokeWidth(radius * 0.41f);
        canvas.drawArc(x - radius, y - radius, x + radius, y + radius, -26.8f, 323.6f, false, paint);
        paint.setStyle(Paint.Style.FILL);
        canvas.drawCircle(x, y, radius / 3, paint);
        paint.setColor(star);
        canvas.drawCircle(x + radius * 0.85f, y - radius * 0.85f, radius * 0.34f, paint);
    }

    /** The head of a note, leaning as when it is written by hand. */
    static void drawNote(Canvas canvas, Paint paint, float x, float y, float size, int color) {
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(color);
        canvas.save();
        canvas.rotate(-20, x, y);
        canvas.drawOval(x - size, y - size * 0.72f, x + size, y + size * 0.72f, paint);
        canvas.restore();
    }

    void drawStars(Canvas canvas, Paint paint, Constellation found, float x, float y, float size, int color, float star) {
        float scale = size / 24;
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(density);
        paint.setColor(faint(color, 0.5f));
        for (int[] link : found.links) {
            float[] one = found.stars.get(link[0]);
            float[] other = found.stars.get(link[1]);
            canvas.drawLine(x + one[0] * scale, y + one[1] * scale, x + other[0] * scale, y + other[1] * scale, paint);
        }
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(color);
        for (float[] one : found.stars) {
            canvas.drawCircle(x + one[0] * scale, y + one[1] * scale, one[2] * scale * star, paint);
        }
    }

    /** What is drawn and says nothing by itself. */
    abstract class Drawn extends View {
        final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final float width;
        private final float height;

        Drawn(Context context, float width, float height) {
            super(context);
            this.width = width;
            this.height = height;
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        }

        @Override
        protected void onMeasure(int across, int down) {
            setMeasuredDimension(dp(width), dp(height));
        }
    }

    final class Moon extends Drawn {
        private final double left;

        Moon(Context context, double left, float size) {
            super(context, size, size);
            this.left = left;
        }

        @Override
        protected void onDraw(Canvas canvas) {
            drawMoon(canvas, paint, getWidth() / 2f, getHeight() / 2f, getWidth() / 2f - dp(1), left);
        }
    }

    /** The head of a note, which is how an AI is told from another. */
    final class Note extends Drawn {
        private final int color;
        private final boolean isWorking;

        Note(Context context, int color, boolean isWorking) {
            super(context, 16, 14);
            this.color = color;
            this.isWorking = isWorking;
        }

        @Override
        protected void onDraw(Canvas canvas) {
            boolean isStill = !isWorking || !moves();
            double time = (android.os.SystemClock.uptimeMillis() % 1600) / 1600.0;
            int now = isStill ? color : faint(color, (float) (0.6 + 0.4 * Math.sin(time * 2 * Math.PI)));
            drawNote(canvas, paint, getWidth() / 2f, getHeight() / 2f, dp(6), now);
            if (!isStill) {
                postInvalidateDelayed(50);
            }
        }
    }

    final class Mark extends Drawn {
        Mark(Context context, float size) {
            super(context, size, size);
        }

        @Override
        protected void onDraw(Canvas canvas) {
            drawMark(canvas, paint, getWidth() / 2f, getHeight() / 2f, getWidth() * 0.37f);
        }
    }

    final class Stars extends Drawn {
        private final Constellation found;
        private final int color;

        Stars(Context context, String name, int color, float size) {
            super(context, size, size);
            this.found = new Constellation(name);
            this.color = color;
        }

        @Override
        protected void onDraw(Canvas canvas) {
            drawStars(canvas, paint, found, 0, 0, getWidth(), color, 0.75f);
        }
    }

    final class Sign extends Drawn {
        private Icon icon;
        private final float size;
        private int color;

        Sign(Context context, Icon icon, int color, float size, float room) {
            super(context, room, room);
            this.icon = icon;
            this.color = color;
            this.size = size;
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_AUTO);
        }

        void show(Icon icon) {
            this.icon = icon;
            invalidate();
        }

        void paint(int color) {
            this.color = color;
            invalidate();
        }

        @Override
        protected void onDraw(Canvas canvas) {
            icon.draw(canvas, paint, getWidth() / 2f, getHeight() / 2f, dp(size), isEnabled() ? color : faint(color, 0.4f));
        }
    }
}
