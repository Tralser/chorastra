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
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

/** The same skies as the window of the computer: the cyanotype at night and the glass plate by day. */
final class Look {
    final int ground;
    final int side;
    final int surface;
    final int ink;
    final int muted;
    final int star;
    final int bad;
    final int accent;
    final int onAccent;
    final int moon;
    final int shade;
    final int[] voices;
    final boolean isLight;
    private final float density;

    Look(Context context) {
        int night = context.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        isLight = night == Configuration.UI_MODE_NIGHT_NO;
        density = context.getResources().getDisplayMetrics().density;
        ground = isLight ? 0xffe3ebea : 0xff11364f;
        side = isLight ? 0xffd3dfdf : 0xff0c2b41;
        surface = isLight ? 0xfff3f7f5 : 0xff194460;
        ink = isLight ? 0xff0f3047 : 0xfff1f4ea;
        muted = isLight ? 0xff3b5a6c : 0xffb3cad4;
        star = isLight ? 0xff8a4b00 : 0xffffe07a;
        bad = isLight ? 0xffab1f3a : 0xffff97a0;
        accent = isLight ? 0xff0f3047 : 0xfff1f4ea;
        onAccent = isLight ? 0xfff3f7f5 : 0xff0c2b41;
        moon = isLight ? 0xfffffef6 : 0xfff7f6e6;
        shade = isLight ? 0xff2d5067 : 0xff0a2536;
        voices = isLight ? new int[] {0xff9f3f0a, 0xff006b60, 0xff3f4bbd, 0xff8a5312, 0xff586300}
            : new int[] {0xffffb07c, 0xff6fe0cf, 0xffb4c0ff, 0xffffd2a6, 0xffd3e27d};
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
        return Color.argb(60, Color.red(muted), Color.green(muted), Color.blue(muted));
    }

    TextView text(Context context, CharSequence said, float size, int color) {
        TextView view = new TextView(context);
        view.setText(said);
        view.setTextSize(size);
        view.setTextColor(color);
        view.setLineSpacing(0, 1.12f);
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
        TextView view = text(context, said, 15, isFull ? onAccent : ink);
        view.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        view.setGravity(android.view.Gravity.CENTER);
        view.setMinHeight(dp(44));
        view.setPadding(dp(18), dp(8), dp(18), dp(8));
        view.setBackground(plate(isFull ? accent : Color.TRANSPARENT, isFull ? 0 : line(), 22));
        view.setOnClickListener(pressed);
        view.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View host, android.view.accessibility.AccessibilityNodeInfo info) {
                super.onInitializeAccessibilityNodeInfo(host, info);
                info.setClassName("android.widget.Button");
            }
        });
        return view;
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

    LinearLayout.LayoutParams small(float right) {
        return place(ViewGroup.LayoutParams.WRAP_CONTENT, 0, 0, 0, right, 0);
    }

    /** What is left of a quota, as a moon that wanes. Without a figure it is a ring of dots. */
    final class Moon extends View {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path lit = new Path();
        private final double left;

        Moon(Context context, double left) {
            super(context);
            this.left = left;
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        }

        @Override
        protected void onMeasure(int width, int height) {
            setMeasuredDimension(dp(36), dp(36));
        }

        @Override
        protected void onDraw(Canvas canvas) {
            float middle = getWidth() / 2f;
            float radius = middle - dp(1);
            if (Double.isNaN(left)) {
                paint.setStyle(Paint.Style.FILL);
                paint.setColor(muted);
                for (int dot = 0; dot < 18; dot++) {
                    double way = dot * Math.PI / 9;
                    canvas.drawCircle(middle + (float) Math.cos(way) * radius, middle + (float) Math.sin(way) * radius, dp(1), paint);
                }
                return;
            }
            float part = (float) Math.max(0, Math.min(1, left / 100));
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(shade);
            canvas.drawCircle(middle, middle, radius, paint);
            if (part > 0) {
                RectF whole = new RectF(middle - radius, middle - radius, middle + radius, middle + radius);
                float across = Math.abs(2 * part - 1) * radius;
                RectF edge = new RectF(middle - across, middle - radius, middle + across, middle + radius);
                lit.reset();
                lit.arcTo(whole, 90, 180);
                lit.arcTo(edge, 270, part > 0.5f ? 180 : -180);
                lit.close();
                paint.setColor(left <= 15 ? bad : moon);
                canvas.drawPath(lit, paint);
            }
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(dp(1));
            paint.setColor(line());
            canvas.drawCircle(middle, middle, radius, paint);
        }
    }

    /** The head of a note, which is how an AI is told from another. */
    final class Note extends View {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final boolean isWorking;

        Note(Context context, int color, boolean isWorking) {
            super(context);
            paint.setColor(color);
            this.isWorking = isWorking;
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        }

        @Override
        protected void onMeasure(int width, int height) {
            setMeasuredDimension(dp(16), dp(14));
        }

        @Override
        protected void onDraw(Canvas canvas) {
            boolean isStill = !isWorking || !android.animation.ValueAnimator.areAnimatorsEnabled();
            double time = (android.os.SystemClock.uptimeMillis() % 1600) / 1600.0;
            paint.setAlpha(isStill ? 255 : (int) (150 + 105 * Math.sin(time * 2 * Math.PI)));
            canvas.rotate(-20, getWidth() / 2f, getHeight() / 2f);
            canvas.drawOval(dp(2), dp(3), getWidth() - dp(2), getHeight() - dp(3), paint);
            if (!isStill) {
                postInvalidateDelayed(50);
            }
        }
    }

    /** The mark: a ring, its heart, and the moon that interrupts it. */
    final class Mark extends View {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);

        Mark(Context context) {
            super(context);
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        }

        @Override
        protected void onMeasure(int width, int height) {
            setMeasuredDimension(dp(30), dp(30));
        }

        @Override
        protected void onDraw(Canvas canvas) {
            float middle = getWidth() / 2f;
            float radius = getWidth() * 0.37f;
            paint.setColor(ink);
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(radius * 0.41f);
            canvas.drawArc(middle - radius, middle - radius, middle + radius, middle + radius, -26.8f, 323.6f, false, paint);
            paint.setStyle(Paint.Style.FILL);
            canvas.drawCircle(middle, middle, radius / 3, paint);
            paint.setColor(isLight ? star : 0xffffd75e);
            canvas.drawCircle(middle + radius * 0.85f, middle - radius * 0.85f, radius * 0.34f, paint);
        }
    }
}
