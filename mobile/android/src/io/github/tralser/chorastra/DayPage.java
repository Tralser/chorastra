package io.github.tralser.chorastra;

import android.content.Context;
import android.text.format.DateUtils;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import org.json.JSONArray;
import org.json.JSONObject;

/** What the four sections share: they are drawn from what the computer says of its day. */
abstract class DayPage implements Main.Page {
    final Main main;
    final Look look;
    /** Null until one is connected. */
    final Computer computer;
    final LinearLayout all;
    final LinearLayout body;
    private final ScrollView scroll;

    DayPage(Main main) {
        this.main = main;
        look = main.look;
        computer = main.computers.now();
        all = Look.column(main);
        body = Look.column(main);
        body.setPadding(look.dp(20), look.dp(4), look.dp(20), look.dp(24));
        scroll = new ScrollView(main);
        scroll.setVerticalScrollBarEnabled(false);
        scroll.addView(body);
    }

    /** What stays on top of the page, and then what moves. */
    final void begin(View... tops) {
        for (View top : tops) {
            all.addView(top);
        }
        all.addView(scroll, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        if (computer == null) {
            welcome();
        } else if (Boolean.FALSE.equals(main.isHere.get(computer))) {
            lost();
        } else if (main.day(computer) != null) {
            show(main.day(computer));
        } else {
            body.addView(look.text(main, main.getString(R.string.looking, computer.called), 16, look.muted), look.wide(20, 0));
        }
    }

    /** The name of a section, with what can be done in it. */
    final LinearLayout heading(String name, View... signs) {
        LinearLayout row = Look.row(main);
        row.setPadding(look.dp(20), look.dp(8), look.dp(8), 0);
        row.addView(look.title(main, name, 30), look.rest());
        for (View sign : signs) {
            row.addView(sign);
        }
        return row;
    }

    @Override
    public final View view() {
        return all;
    }

    @Override
    public final JSONObject wanted() {
        return computer == null ? null : Main.asked("today");
    }

    @Override
    public final void show(JSONObject day) {
        if (!day.has("chats")) {
            return;
        }
        int seen = scroll.getScrollY();
        body.removeAllViews();
        draw(day);
        scroll.post(() -> scroll.scrollTo(0, seen));
    }

    abstract void draw(JSONObject day);

    private void welcome() {
        body.addView(look.title(main, main.getString(R.string.welcome), 28), look.wide(26, 8));
        body.addView(look.text(main, main.getString(R.string.welcome_about), 16, look.muted), look.wide(0, 22));
        body.addView(look.pill(main, main.getString(R.string.connect_title), true, view -> main.scan()), look.small(0));
    }

    @Override
    public void lost() {
        body.removeAllViews();
        body.addView(look.title(main, main.getString(R.string.lost, computer.called), 24), look.wide(22, 8));
        body.addView(look.text(main, main.getString(R.string.lost_about), 16, look.muted), look.wide(0, 18));
        for (Computer other : main.computers.all) {
            if (other != computer && Boolean.TRUE.equals(main.isHere.get(other))) {
                body.addView(look.pill(main, main.getString(R.string.use_other, other.called), true, view -> main.choose(other)), below());
            }
        }
        body.addView(look.pill(main, main.getString(R.string.connect_again), false, view -> main.scan()), below());
    }

    /** The place of a button that has another one under it. */
    private LinearLayout.LayoutParams below() {
        LinearLayout.LayoutParams place = look.small(0);
        place.bottomMargin = look.dp(10);
        return place;
    }

    final void title(int name) {
        body.addView(look.title(main, main.getString(name), 23), look.wide(20, 6));
    }

    final void open(JSONObject chat, String title) {
        main.go(new ChatPage(main, computer, chat.optString("project"), chat.optString("session"), title));
    }

    static List<JSONObject> list(JSONObject day, String name) {
        List<JSONObject> found = new ArrayList<>();
        JSONArray all = day == null ? null : day.optJSONArray(name);
        for (int at = 0; all != null && at < all.length(); at++) {
            found.add(all.optJSONObject(at));
        }
        return found;
    }

    /** The chats, from the last one. */
    static List<JSONObject> chats(JSONObject day) {
        List<JSONObject> found = list(day, "chats");
        found.sort((one, other) -> Double.compare(other.optDouble("last", 0), one.optDouble("last", 0)));
        return found;
    }

    /** How long ago, to be read after something else. */
    static String ago(Context context, double at) {
        long now = System.currentTimeMillis();
        long then = Math.min(now, (long) (at * 1000)); // two clocks are never quite the same
        if (now - then < DateUtils.MINUTE_IN_MILLIS) {
            return context.getString(R.string.just_now);
        }
        String said = DateUtils.getRelativeTimeSpanString(then, now, DateUtils.MINUTE_IN_MILLIS, DateUtils.FORMAT_ABBREV_ALL).toString();
        return said.isEmpty() ? said : said.substring(0, 1).toLowerCase(Locale.getDefault()) + said.substring(1);
    }
}
