package io.github.tralser.chorastra;

import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

/** A plate that comes up from the edge of the hand, with something to choose or to read. */
final class Sheet extends FrameLayout {
    private static final long COMES = 240;

    private final Main main;
    private final Look look;
    private final View veil;
    private final LinearLayout plate;
    private final LinearLayout body;
    private Runnable closed = () -> {};
    private boolean isGoing;

    Sheet(Main main, CharSequence title) {
        super(main);
        this.main = main;
        look = main.look;
        veil = new View(main);
        veil.setBackgroundColor(0x88000000);
        veil.setOnClickListener(view -> close());
        veil.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        addView(veil);
        plate = Look.column(main);
        plate.setBackground(look.plate(look.surface, 0, 24));
        plate.setPadding(look.dp(8), look.dp(10), look.dp(8), look.dp(14));
        plate.setClickable(true);
        plate.setAccessibilityPaneTitle(title);
        View grip = new View(main);
        grip.setBackground(look.plate(look.line(), 0, 2));
        LinearLayout.LayoutParams middle = new LinearLayout.LayoutParams(look.dp(38), look.dp(4));
        middle.gravity = Gravity.CENTER_HORIZONTAL;
        middle.bottomMargin = look.dp(8);
        plate.addView(grip, middle);
        if (title != null) {
            plate.addView(look.title(main, title, 23), look.place(ViewGroup.LayoutParams.MATCH_PARENT, 0, 14, 2, 14, 6));
        }
        body = Look.column(main);
        ScrollView scroll = new ScrollView(main);
        scroll.addView(body);
        plate.addView(scroll);
        FrameLayout.LayoutParams below = new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT, Gravity.BOTTOM);
        below.setMargins(look.dp(8), look.dp(56), look.dp(8), look.dp(8));
        addView(plate, below);
    }

    Sheet about(CharSequence said) {
        body.addView(look.text(main, said, 16, look.muted), look.place(ViewGroup.LayoutParams.MATCH_PARENT, 0, 14, 2, 14, 10));
        return this;
    }

    Sheet choice(Icon icon, CharSequence name, CharSequence hint, Runnable chosen) {
        return choice(look.new Sign(main, icon, look.ink, 22, 26), name, hint, chosen);
    }

    /** Something to choose, with what is drawn before it. Choosing closes the sheet. */
    Sheet choice(View drawn, CharSequence name, CharSequence hint, Runnable chosen) {
        LinearLayout row = Look.row(main);
        row.setMinimumHeight(look.dp(54));
        row.setPadding(look.dp(14), look.dp(6), look.dp(14), look.dp(6));
        row.setBackground(look.plate(0, 0, 14));
        if (drawn != null) {
            row.addView(drawn, look.small(16));
        }
        LinearLayout words = Look.column(main);
        TextView title = look.strong(main, name, 16.5f, look.ink);
        title.setMaxLines(2);
        title.setEllipsize(TextUtils.TruncateAt.END);
        words.addView(title);
        if (!TextUtils.isEmpty(hint)) {
            words.addView(look.text(main, hint, 14, look.muted));
        }
        row.addView(words, look.rest());
        Look.press(row, view -> {
            close();
            chosen.run();
        });
        body.addView(row);
        return this;
    }

    Sheet view(View view) {
        body.addView(view, look.place(ViewGroup.LayoutParams.MATCH_PARENT, 0, 14, 4, 14, 8));
        return this;
    }

    /** What the sheet is for, at its end. */
    Sheet button(CharSequence name, boolean isFull, Runnable pressed) {
        plate.addView(look.pill(main, name, isFull, view -> {
            close();
            pressed.run();
        }), look.place(ViewGroup.LayoutParams.MATCH_PARENT, 0, 14, 8, 14, 0));
        return this;
    }

    Sheet then(Runnable closed) {
        this.closed = closed;
        return this;
    }

    void open() {
        main.showSheet(this);
        veil.setAlpha(0);
        veil.animate().alpha(1).setDuration(COMES);
        plate.setTranslationY(look.dp(420));
        plate.animate().translationY(0).setDuration(COMES).setInterpolator(new android.view.animation.DecelerateInterpolator(1.6f));
    }

    void close() {
        if (isGoing) {
            return;
        }
        isGoing = true;
        main.forget(this);
        closed.run();
        veil.animate().alpha(0).setDuration(COMES / 2);
        plate.animate().translationY(plate.getHeight() + look.dp(40)).setDuration(COMES / 2).withEndAction(() -> {
            if (getParent() instanceof ViewGroup parent) {
                parent.removeView(this);
            }
        });
    }
}
