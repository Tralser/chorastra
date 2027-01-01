package io.github.tralser.chorastra;

import android.text.TextUtils;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.time.LocalDate;
import java.time.format.DateTimeFormatter;
import java.util.Locale;
import org.json.JSONObject;

/** What waits for the user, what is at work, and what will go out by itself. */
final class TodayPage extends DayPage {
    TodayPage(Main main) {
        super(main);
        String pattern = android.text.format.DateFormat.getBestDateTimePattern(Locale.getDefault(), "EEEEdMMMM");
        String day = LocalDate.now().format(DateTimeFormatter.ofPattern(pattern, Locale.getDefault()));
        LinearLayout top = heading(day.substring(0, 1).toUpperCase(Locale.getDefault()) + day.substring(1));
        begin(top);
    }

    @Override
    void draw(JSONObject day) {
        boolean isQuiet = true;
        if (!list(day, "waiting").isEmpty()) {
            title(R.string.waiting);
            list(day, "waiting").forEach(this::waits);
            isQuiet = false;
        }
        if (!list(day, "working").isEmpty()) {
            title(R.string.working);
            list(day, "working").forEach(this::works);
            isQuiet = false;
        }
        if (!list(day, "later").isEmpty()) {
            title(R.string.later);
            list(day, "later").forEach(this::later);
            isQuiet = false;
        }
        if (isQuiet) {
            body.addView(look.title(main, main.getString(R.string.quiet), 23), look.wide(16, 4));
            body.addView(look.text(main, main.getString(R.string.quiet_about), 16, look.muted));
        }
        Week week = Week.of(main, look, day);
        if (week != null) {
            title(R.string.two_weeks);
            body.addView(week, look.wide(0, 0));
        }
    }

    private void waits(JSONObject one) {
        LinearLayout card = look.card(main);
        LinearLayout head = Look.row(main);
        head.addView(look.new Note(main, look.star, false), look.small(8));
        head.addView(look.strong(main, one.optString("about"), 14, look.star), look.rest());
        head.addView(look.sign(main, Icon.CLOSE, look.muted, main.getString(R.string.dismiss),
            view -> main.act(computer, Main.with(Main.asked("dismiss"), "task", one.optString("task")))),
            new LinearLayout.LayoutParams(look.dp(40), look.dp(36)));
        card.addView(head);
        card.addView(few(one.optString("text")), look.wide(2, 10));
        boolean isChanges = one.optString("kind").equals("changes");
        LinearLayout foot = Look.row(main);
        foot.addView(look.pill(main, main.getString(isChanges ? R.string.review : R.string.open), true, view -> {
            if (isChanges) {
                main.go(new ReviewPage(main, computer, one.optString("task"), one.optString("text")));
            } else {
                open(one, one.optString("text"));
            }
        }), look.small(12));
        String about = main.getString(R.string.project_when, one.optString("project"), ago(main, one.optDouble("at", 0)));
        foot.addView(look.text(main, about, 13, look.muted), look.rest());
        card.addView(foot);
        body.addView(card, look.wide(0, 10));
    }

    private TextView few(String said) {
        TextView text = look.text(main, said, 16.5f, look.ink);
        text.setMaxLines(3);
        text.setEllipsize(TextUtils.TruncateAt.END);
        return text;
    }

    private void works(JSONObject one) {
        LinearLayout row = Look.row(main);
        row.setMinimumHeight(look.dp(56));
        row.setBackground(look.plate(0, 0, 14));
        row.addView(look.new Note(main, look.voice(one.optString("who")), true), look.small(12));
        LinearLayout words = Look.column(main);
        TextView said = few(one.optString("text"));
        said.setMaxLines(2);
        words.addView(said);
        words.addView(look.text(main, main.getString(R.string.project_when, one.optString("project"), ago(main, one.optDouble("since", 0))), 13, look.muted));
        row.addView(words, look.rest());
        View stop = look.sign(main, Icon.STOP, look.ink, main.getString(R.string.stop), view -> main.act(computer,
            Main.with(Main.with(Main.with(Main.asked("stop"), "project", one.optString("project")), "session", one.optString("session")),
                "turn", one.optString("task"))));
        row.addView(stop);
        Look.press(row, view -> open(one, one.optString("text")));
        body.addView(row);
    }

    private void later(JSONObject one) {
        LinearLayout row = Look.row(main);
        row.setMinimumHeight(look.dp(56));
        row.setBackground(look.plate(0, 0, 14));
        boolean isFailed = !one.isNull("trouble");
        row.addView(look.new Sign(main, Icon.CLOCK, isFailed ? look.bad : look.muted, 20, 24), look.small(12));
        LinearLayout words = Look.column(main);
        TextView said = few(one.optString("text"));
        said.setMaxLines(2);
        words.addView(said);
        words.addView(look.text(main, isFailed ? one.optString("trouble") : one.optString("goes"), 13, isFailed ? look.bad : look.muted));
        row.addView(words, look.rest());
        Look.press(row, view -> new Sheet(main, main.getString(R.string.later)).about(one.optString("text"))
            .choice(Icon.SEND, main.getString(R.string.send_now), null, () -> settle(one, true))
            .choice(Icon.CLOSE, main.getString(R.string.do_not_send), null, () -> settle(one, false)).open());
        body.addView(row);
    }

    private void settle(JSONObject one, boolean isWanted) {
        main.act(computer, Main.with(Main.with(Main.asked("settle"), "id", one.optLong("id")), "wanted", isWanted));
    }
}
