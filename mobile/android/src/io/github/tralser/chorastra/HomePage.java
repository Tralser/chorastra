package io.github.tralser.chorastra;

import android.app.AlertDialog;
import android.graphics.Typeface;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.TextUtils;
import android.text.format.DateUtils;
import android.text.style.RelativeSizeSpan;
import android.text.style.StyleSpan;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONObject;

/** Ask, and see what was answered. Which computer it is for is written small at the top, for whoever has several. */
final class HomePage implements Main.Page {
    /** The project of a chat that is of none. */
    private static final String GENERAL = "general";
    private static final int CHATS = 40;
    private static final int WAITING = 3;

    private final Main main;
    private final Look look;
    private final Computer computer;
    private final LinearLayout all;
    private final TextView which;
    private final ScrollView scroll;
    private final LinearLayout body;
    private Composer composer;
    private TextView where;

    HomePage(Main main) {
        this.main = main;
        look = main.look;
        computer = main.computers.now();
        all = Look.column(main);
        LinearLayout top = Look.row(main);
        top.setPadding(look.dp(20), look.dp(10), look.dp(8), look.dp(2));
        top.addView(look.new Mark(main), look.small(10));
        top.addView(look.title(main, "Chorastra", 25), look.place(0, 1, 0, 0, 0, 0));
        which = look.text(main, "", 15, look.muted);
        which.setGravity(Gravity.CENTER_VERTICAL);
        which.setMinHeight(look.dp(48));
        which.setMaxWidth(look.dp(170));
        which.setSingleLine();
        which.setEllipsize(TextUtils.TruncateAt.END);
        which.setPadding(look.dp(12), 0, look.dp(12), 0);
        which.setBackground(look.plate(0, 0, 14));
        which.setOnClickListener(view -> chooseComputer());
        top.addView(which);
        all.addView(top);
        body = Look.column(main);
        body.setPadding(look.dp(20), look.dp(6), look.dp(20), look.dp(24));
        scroll = new ScrollView(main);
        scroll.addView(body);
        all.addView(scroll, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        showComputers();
        if (computer == null) {
            welcome();
            return;
        }
        compose();
        if (Boolean.FALSE.equals(main.isHere.get(computer))) {
            lost();
        } else if (main.days.containsKey(computer)) {
            show(main.days.get(computer));
        } else {
            body.addView(look.text(main, main.getString(R.string.looking, computer.called), 16, look.muted), look.wide(20, 0));
            composer.view.setVisibility(View.GONE);
        }
    }

    @Override
    public View view() {
        return all;
    }

    @Override
    public JSONObject wanted() {
        return computer == null ? null : Main.asked("today");
    }

    private void welcome() {
        body.addView(look.title(main, main.getString(R.string.welcome), 24), look.wide(26, 8));
        body.addView(look.text(main, main.getString(R.string.welcome_about), 16, look.muted), look.wide(0, 22));
        body.addView(look.pill(main, main.getString(R.string.connect_title), true, view -> main.scan()), look.small(0));
    }

    /** What is asked here starts a chat, in the project where the last one was. */
    private void compose() {
        composer = new Composer(main, computer, new Composer.Place() {
            @Override
            public String project() {
                return HomePage.this.project();
            }

            @Override
            public String session() {
                return "";
            }

            @Override
            public void sent(String project, String session, String text) {
                main.go(new ChatPage(main, computer, project, session, text));
            }
        });
        where = look.text(main, "", 14, look.muted);
        where.setGravity(Gravity.CENTER_VERTICAL);
        where.setMinHeight(look.dp(40));
        where.setPadding(look.dp(4), 0, look.dp(4), 0);
        where.setOnClickListener(view -> chooseProject());
        composer.view.addView(where, 0);
        all.addView(composer.view);
        showProject();
    }

    private List<String> projects() {
        Set<String> found = new LinkedHashSet<>();
        JSONObject day = main.days.get(computer);
        JSONArray chats = day == null ? null : day.optJSONArray("chats");
        for (int at = 0; chats != null && at < chats.length(); at++) {
            found.add(chats.optJSONObject(at).optString("project"));
        }
        found.add(GENERAL);
        return List.copyOf(found);
    }

    private String project() {
        List<String> all = projects();
        String chosen = main.projects.get(computer);
        return chosen != null && all.contains(chosen) ? chosen : all.get(0);
    }

    private void showProject() {
        where.setText(main.getString(R.string.new_chat_in, project()) + "  \u25be");
    }

    private void chooseProject() {
        String[] all = projects().toArray(new String[0]);
        new AlertDialog.Builder(main).setTitle(R.string.project_title).setItems(all, (dialog, at) -> {
            main.projects.put(computer, all[at]);
            showProject();
        }).show();
    }

    /** The name of the computer, and whether another one has something working. */
    void showComputers() {
        which.setVisibility(computer == null ? View.GONE : View.VISIBLE);
        if (computer != null) {
            which.setText(computer.called + "  \u25be");
            which.setContentDescription(main.getString(R.string.which_computer, computer.called));
        }
    }

    private void chooseComputer() {
        List<Computer> computers = List.copyOf(main.computers.all);
        List<CharSequence> shown = new ArrayList<>();
        for (Computer one : computers) {
            Boolean isHere = main.isHere.get(one);
            JSONObject day = main.days.get(one);
            int working = Boolean.TRUE.equals(isHere) && day != null ? day.optJSONArray("working").length() : 0;
            int how = isHere == null ? R.string.is_looked_for : isHere ? R.string.is_here : R.string.not_here;
            String state = working == 0 ? main.getString(how) : main.getResources().getQuantityString(R.plurals.working_count, working, working);
            SpannableStringBuilder line = new SpannableStringBuilder(one.called);
            if (one == computer) {
                line.setSpan(new StyleSpan(Typeface.BOLD), 0, line.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            }
            line.append("\n").append(state);
            line.setSpan(new RelativeSizeSpan(0.8f), one.called.length(), line.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            shown.add(line);
        }
        new AlertDialog.Builder(main).setTitle(R.string.computers).setItems(shown.toArray(new CharSequence[0]), (dialog, at) -> {
            if (computers.get(at) != computer) {
                main.choose(computers.get(at));
            }
        }).setPositiveButton(R.string.connect_other, (dialog, at) -> main.scan())
            .setNeutralButton(R.string.change, (dialog, at) -> main.manage(computer)).show();
    }

    @Override
    public void lost() {
        composer.view.setVisibility(View.GONE);
        body.removeAllViews();
        body.addView(look.title(main, main.getString(R.string.lost, computer.called), 22), look.wide(22, 8));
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

    @Override
    public void show(JSONObject day) {
        main.days.put(computer, day);
        composer.view.setVisibility(View.VISIBLE);
        composer.showVoices();
        showProject();
        int seen = scroll.getScrollY();
        body.removeAllViews();
        moons(day.optJSONArray("voices"));
        jobs(main.getString(R.string.working), day.optJSONArray("working"), true);
        jobs(main.getString(R.string.waiting), day.optJSONArray("waiting"), false);
        JSONArray chats = day.optJSONArray("chats");
        if (chats == null || chats.length() == 0) {
            body.addView(look.title(main, main.getString(R.string.first), 24), look.wide(24, 6));
            body.addView(look.text(main, main.getString(R.string.first_about), 16, look.muted));
            return;
        }
        body.addView(look.title(main, main.getString(R.string.chats), 23), look.wide(18, 4));
        List<JSONObject> last = new ArrayList<>();
        for (int at = 0; at < chats.length(); at++) {
            last.add(chats.optJSONObject(at));
        }
        last.sort((one, other) -> Double.compare(other.optDouble("last", 0), one.optDouble("last", 0)));
        last.subList(0, Math.min(CHATS, last.size())).forEach(chat -> body.addView(chat(chat)));
        scroll.post(() -> scroll.scrollTo(0, seen));
    }

    private void moons(JSONArray voices) {
        LinearLayout row = Look.row(main);
        for (int at = 0; voices != null && at < voices.length(); at++) {
            JSONObject voice = voices.optJSONObject(at);
            if (voice.isNull("left")) {
                continue;
            }
            LinearLayout one = Look.column(main);
            one.setGravity(Gravity.CENTER_HORIZONTAL);
            one.addView(look.new Moon(main, voice.optDouble("left")));
            one.addView(look.text(main, voice.optInt("left") + " %", 15, look.ink));
            one.addView(look.text(main, voice.optString("shown"), 13, look.muted));
            row.addView(one, look.small(26));
        }
        if (row.getChildCount() > 0) {
            HorizontalScrollView slide = new HorizontalScrollView(main);
            slide.setHorizontalScrollBarEnabled(false);
            slide.addView(row);
            body.addView(slide, look.wide(8, 4));
        }
    }

    private void jobs(String title, JSONArray jobs, boolean isWorking) {
        if (jobs == null || jobs.length() == 0) {
            return;
        }
        body.addView(look.title(main, title, 23), look.wide(18, 4));
        for (int at = 0; at < Math.min(isWorking ? jobs.length() : WAITING, jobs.length()); at++) {
            JSONObject job = jobs.optJSONObject(at);
            LinearLayout row = Look.row(main);
            row.setMinimumHeight(look.dp(48));
            int color = isWorking ? look.voice(job.optString("who")) : look.star;
            row.addView(look.new Note(main, color, isWorking), look.small(10));
            TextView said = look.text(main, job.optString("text"), 16, look.ink);
            said.setMaxLines(2);
            said.setEllipsize(TextUtils.TruncateAt.END);
            row.addView(said, look.place(0, 1, 0, 6, 0, 6));
            press(row, job.optString("project"), job.optString("session"), job.optString("text"));
            body.addView(row);
        }
    }

    private View chat(JSONObject chat) {
        LinearLayout row = Look.row(main);
        row.setMinimumHeight(look.dp(56));
        TextView title = look.text(main, chat.optString("title"), 17, look.ink);
        title.setSingleLine();
        title.setEllipsize(TextUtils.TruncateAt.END);
        LinearLayout names = Look.column(main);
        names.addView(title);
        names.addView(look.text(main, chat.optString("project"), 13, look.muted));
        row.addView(names, look.place(0, 1, 0, 6, 12, 6));
        if (chat.optBoolean("busy")) {
            row.addView(look.new Note(main, look.star, true), look.small(8));
        }
        long now = System.currentTimeMillis();
        long at = Math.min(now, (long) (chat.optDouble("last", 0) * 1000)); // two clocks are never quite the same
        row.addView(look.text(main, DateUtils.getRelativeTimeSpanString(at, now, DateUtils.MINUTE_IN_MILLIS,
            DateUtils.FORMAT_ABBREV_ALL), 13, look.muted));
        press(row, chat.optString("project"), chat.optString("session"), chat.optString("title"));
        return row;
    }

    private void press(View row, String project, String session, String title) {
        row.setBackground(look.plate(0, 0, 10));
        row.setOnClickListener(view -> main.go(new ChatPage(main, computer, project, session, title)));
    }
}
