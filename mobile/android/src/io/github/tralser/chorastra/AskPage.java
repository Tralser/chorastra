package io.github.tralser.chorastra;

import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.time.LocalTime;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONObject;

/** Ask, which is what the app is for: the sky with what is left, the ways of asking, and where to go on. */
final class AskPage extends DayPage {
    /** The project of a chat that is of none. */
    private static final String GENERAL = "general";
    private static final int LAST = 3;

    private final LinearLayout top;
    private final TextView greeting;
    private final TextView which;
    private final Sky sky;
    private Composer composer;
    private TextView where;

    AskPage(Main main) {
        super(main);
        top = Look.column(main);
        LinearLayout names = Look.row(main);
        names.setPadding(look.dp(20), look.dp(8), look.dp(8), look.dp(2));
        names.addView(look.new Mark(main, 34), look.small(12));
        LinearLayout words = Look.column(main);
        greeting = look.title(main, greet(), 27);
        words.addView(greeting);
        which = look.text(main, "", 13, look.muted);
        which.setSingleLine();
        which.setEllipsize(TextUtils.TruncateAt.END);
        words.addView(which);
        names.addView(words, look.rest());
        names.addView(look.sign(main, Icon.DOTS, look.ink, main.getString(R.string.more), view -> main.showMore()));
        top.addView(names);
        sky = new Sky(main, look);
        sky.setVisibility(View.GONE);
        sky.setOnClickListener(view -> main.go(Main.Section.QUOTAS));
        top.addView(sky, look.wide(4, 0));
        showComputers();
        if (computer != null) {
            compose();
        }
        begin(top);
        if (composer != null) {
            all.addView(composer.view);
        }
    }

    private String greet() {
        int hour = LocalTime.now().getHour();
        return main.getString(hour < 6 || hour >= 20 ? R.string.good_night : hour < 13 ? R.string.good_morning : R.string.good_afternoon);
    }

    Composer composer() {
        return composer;
    }

    @Override
    public View top() {
        return top;
    }

    @Override
    public void typing(boolean isTyping) {
        boolean isUseful = !isTyping && computer != null && main.day(computer) != null && !TextUtils.isEmpty(sky.getContentDescription());
        sky.setVisibility(isUseful ? View.VISIBLE : View.GONE);
    }

    /** What is asked here starts a chat, in the project where the last one was. */
    private void compose() {
        composer = new Composer(main, computer, new Composer.Place() {
            @Override
            public String project() {
                return AskPage.this.project();
            }

            @Override
            public String session() {
                return "";
            }

            @Override
            public void sent(String project, String session, String text) {
                main.go(new ChatPage(main, computer, project, session, text));
            }
        }, main.draft(computer, "", ""));
        where = look.text(main, "", 14, look.muted);
        where.setGravity(Gravity.CENTER_VERTICAL);
        where.setMinHeight(look.dp(34));
        where.setPadding(look.dp(6), 0, look.dp(6), 0);
        where.setBackground(look.plate(0, 0, 10));
        Look.press(where, view -> chooseProject());
        composer.view.addView(where, 0, look.small(0));
        showProject();
    }

    private List<String> projects() {
        Set<String> found = new LinkedHashSet<>();
        chats(main.day(computer)).forEach(chat -> found.add(chat.optString("project")));
        found.add(GENERAL);
        return List.copyOf(found);
    }

    private String project() {
        List<String> all = projects();
        String chosen = main.projects.get(computer);
        return chosen != null && all.contains(chosen) ? chosen : all.get(0);
    }

    private void showProject() {
        where.setText(main.getString(R.string.new_chat_in, project()) + "  ▾");
    }

    private void chooseProject() {
        Sheet sheet = new Sheet(main, main.getString(R.string.project_title));
        String now = project();
        for (String one : projects()) {
            sheet.choice(look.new Stars(main, one, one.equals(now) ? look.star : look.muted, 30), one, null, () -> {
                main.projects.put(computer, one);
                showProject();
                composer.showOptions();
            });
        }
        sheet.open();
    }

    /** With several computers, which one answers is written small. */
    void showComputers() {
        which.setText(computer == null ? "" : computer.called);
        which.setVisibility(main.computers.all.size() > 1 ? View.VISIBLE : View.GONE);
    }

    @Override
    public void lost() {
        if (composer != null) {
            composer.view.setVisibility(View.GONE);
        }
        sky.setVisibility(View.GONE);
        super.lost();
    }

    @Override
    void draw(JSONObject day) {
        greeting.setText(greet());
        sky.show(day);
        composer.view.setVisibility(View.VISIBLE);
        composer.showOptions();
        showProject();
        news(day);
        ways(day);
        List<JSONObject> chats = chats(day);
        if (chats.isEmpty()) {
            body.addView(look.text(main, main.getString(R.string.first_about), 16, look.muted), look.wide(16, 0));
            return;
        }
        title(R.string.go_on_with);
        for (JSONObject chat : chats.subList(0, Math.min(LAST, chats.size()))) {
            body.addView(ChatsPage.line(this, chat));
        }
    }

    /** One line for what happens now, which opens the section that has it all. */
    private void news(JSONObject day) {
        for (JSONObject job : list(day, "working")) {
            LinearLayout row = Look.row(main);
            row.setMinimumHeight(look.dp(46));
            row.setBackground(look.plate(0, 0, 12));
            row.addView(look.new Note(main, look.voice(job.optString("who")), true), look.small(12));
            TextView said = look.text(main, job.optString("text"), 16, look.ink);
            said.setSingleLine();
            said.setEllipsize(TextUtils.TruncateAt.END);
            row.addView(said, look.rest());
            Look.press(row, view -> open(job, job.optString("text")));
            body.addView(row);
        }
        int waiting = list(day, "waiting").size();
        if (waiting > 0) {
            LinearLayout row = Look.row(main);
            row.setMinimumHeight(look.dp(46));
            row.setBackground(look.plate(0, 0, 12));
            row.addView(look.new Note(main, look.star, false), look.small(12));
            row.addView(look.strong(main, main.getResources().getQuantityString(R.plurals.waiting_count, waiting, waiting), 16, look.star), look.rest());
            row.addView(look.new Sign(main, Icon.SEND, look.star, 18, 24));
            row.getChildAt(2).setRotation(90);
            Look.press(row, view -> main.go(Main.Section.TODAY));
            body.addView(row);
        }
    }

    /** The ways of asking, each one with what it is for. */
    private void ways(JSONObject day) {
        title(R.string.ways);
        LinearLayout row = Look.row(main);
        row.setBaselineAligned(false);
        way(row, Icon.CHORD, Composer.COUNCIL, R.string.way_council, R.string.way_council_short);
        way(row, Icon.STEPS, Composer.PLAN, R.string.way_plan, R.string.way_plan_short);
        way(row, Icon.HAND, Composer.AGENT, R.string.way_agent, R.string.way_agent_short);
        ((LinearLayout.LayoutParams) row.getChildAt(2).getLayoutParams()).rightMargin = 0;
        body.addView(row);
        JSONArray advice = day.optJSONArray("advice");
        if (advice != null && advice.length() > 0) {
            body.addView(look.text(main, advice.optString(0), 14, look.muted), look.wide(12, 0));
        }
    }

    private void way(LinearLayout row, Icon icon, String mode, int name, int about) {
        LinearLayout card = Look.column(main);
        card.setBackground(look.plate(look.surface, 0, 16));
        card.setPadding(look.dp(13), look.dp(12), look.dp(10), look.dp(12));
        card.addView(look.new Sign(main, icon, look.star, 24, 26));
        card.addView(look.strong(main, main.getString(name), 15.5f, look.ink), look.wide(6, 1));
        card.addView(look.text(main, main.getString(about), 13, look.muted));
        Look.press(card, view -> composer.begin(mode));
        LinearLayout.LayoutParams place = look.place(0, 1, 0, 2, 10, 0);
        place.height = LinearLayout.LayoutParams.MATCH_PARENT;
        row.addView(card, place);
    }
}
