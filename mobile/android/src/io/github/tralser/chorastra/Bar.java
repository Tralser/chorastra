package io.github.tralser.chorastra;

import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.util.EnumMap;
import java.util.Map;
import java.util.function.Consumer;
import org.json.JSONObject;

/** The four sections, at the reach of the thumb. */
final class Bar extends LinearLayout {
    private record Place(LinearLayout whole, Look.Sign sign, TextView name) {}

    private final Look look;
    private final Map<Main.Section, Place> places = new EnumMap<>(Main.Section.class);
    private final TextView count;
    private boolean isWanted;
    private boolean isTyping;

    Bar(Main main, Consumer<Main.Section> chosen) {
        super(main);
        look = main.look;
        setBackgroundColor(look.side);
        setPadding(look.dp(6), look.dp(4), look.dp(6), look.dp(4));
        count = look.strong(main, "", 11, look.isLight ? look.surface : look.side);
        count.setGravity(Gravity.CENTER);
        count.setMinWidth(look.dp(18));
        count.setPadding(look.dp(5), 0, look.dp(5), look.dp(1));
        count.setBackground(look.plate(look.star, 0, 9));
        count.setVisibility(GONE);
        for (Main.Section section : Main.Section.values()) {
            LinearLayout whole = Look.column(main);
            whole.setGravity(Gravity.CENTER);
            whole.setMinimumHeight(look.dp(54));
            whole.setBackground(look.plate(0, 0, 16));
            Look.Sign sign = look.new Sign(main, section.icon, look.muted, 23, 30);
            FrameLayout around = new FrameLayout(main);
            around.addView(sign, new FrameLayout.LayoutParams(look.dp(30), look.dp(28), Gravity.CENTER));
            if (section == Main.Section.TODAY) {
                around.addView(count, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, look.dp(18), Gravity.TOP | Gravity.END));
            }
            whole.addView(around, new LayoutParams(look.dp(58), look.dp(28)));
            TextView name = look.strong(main, main.getString(section.name), 12, look.muted);
            whole.addView(name, look.small(0));
            Look.press(whole, view -> chosen.accept(section));
            addView(whole, look.rest());
            places.put(section, new Place(whole, sign, name));
        }
    }

    /** Nothing chosen is a page that is deeper, which needs the whole screen. */
    void choose(Main.Section chosen, boolean isUseful) {
        isWanted = chosen != null && isUseful;
        places.forEach((section, place) -> {
            int color = section == chosen ? look.star : look.muted;
            place.sign.paint(color);
            place.name.setTextColor(section == chosen ? look.ink : look.muted);
            place.whole.setSelected(section == chosen);
        });
        fit();
    }

    void typing(boolean isTyping) {
        this.isTyping = isTyping;
        fit();
    }

    private void fit() {
        setVisibility(isWanted && !isTyping ? View.VISIBLE : View.GONE);
    }

    /** How many things wait for the user. */
    void show(JSONObject day) {
        int waiting = day.optJSONArray("waiting") == null ? 0 : day.optJSONArray("waiting").length();
        count.setText(String.valueOf(waiting));
        count.setVisibility(waiting == 0 ? GONE : VISIBLE);
    }
}
