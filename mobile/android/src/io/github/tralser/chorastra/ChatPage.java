package io.github.tralser.chorastra;

import android.graphics.Typeface;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.util.LinkedHashMap;
import java.util.Map;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** A chat of a computer: what was said, and what to say now. */
final class ChatPage implements Main.Page {
    private final Main main;
    private final Look look;
    private final Computer computer;
    private final String project;
    private final String session;
    private final Composer composer;
    private final LinearLayout all;
    private final LinearLayout said;
    private final ScrollView scroll;
    /** What is drawn of each turn, so that only what changes is drawn again. */
    private final Map<String, View> drawn = new LinkedHashMap<>();
    private final Map<String, String> known = new LinkedHashMap<>();
    /** The last thing that was said stays in sight, also when the keyboard comes, unless the user went up to read. */
    private boolean isAtEnd = true;

    ChatPage(Main main, Computer computer, String project, String session, String title) {
        this.main = main;
        this.look = main.look;
        this.computer = computer;
        this.project = project;
        this.session = session;
        all = Look.column(main);
        LinearLayout top = Look.row(main);
        top.setPadding(look.dp(6), look.dp(6), look.dp(20), look.dp(4));
        TextView back = look.text(main, "‹", 34, look.ink);
        back.setGravity(Gravity.CENTER);
        back.setContentDescription(main.getString(R.string.back));
        back.setOnClickListener(view -> main.home());
        top.addView(back, new LinearLayout.LayoutParams(look.dp(48), look.dp(48)));
        LinearLayout names = Look.column(main);
        TextView name = look.title(main, title, 21);
        name.setSingleLine();
        name.setEllipsize(TextUtils.TruncateAt.END);
        names.addView(name);
        // With several computers it is always clear where this is.
        String place = main.computers.all.size() > 1 ? main.getString(R.string.in_computer, project, computer.called) : project;
        names.addView(look.text(main, place, 13, look.muted));
        top.addView(names, look.place(0, 1, 0, 0, 0, 0));
        all.addView(top);

        said = Look.column(main);
        said.setPadding(look.dp(20), look.dp(8), look.dp(20), look.dp(20));
        scroll = new ScrollView(main);
        scroll.addView(said);
        scroll.setOnScrollChangeListener((view, x, y, oldX, oldY) -> isAtEnd = y + scroll.getHeight() >= said.getHeight() - look.dp(60));
        View.OnLayoutChangeListener stay = (view, left, topAt, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
            if (isAtEnd && bottom - topAt != oldBottom - oldTop) {
                scroll.post(() -> scroll.scrollTo(0, said.getHeight()));
            }
        };
        scroll.addOnLayoutChangeListener(stay);
        said.addOnLayoutChangeListener(stay);
        all.addView(scroll, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));

        composer = new Composer(main, computer, new Composer.Place() {
            @Override
            public String project() {
                return project;
            }

            @Override
            public String session() {
                return session;
            }

            @Override
            public void sent(String project, String session, String text) {
                isAtEnd = true;
                scroll.scrollTo(0, said.getHeight());
                main.hurry();
            }
        });
        all.addView(composer.view);
        said.addView(look.text(main, main.getString(R.string.loading), 16, look.muted));
    }

    /** The answer that is on its way comes to the phone, also if it was asked at the computer. */
    void watch() {
        if (composer.isWorking()) {
            Watch.start(main, computer, project, session, false);
        }
    }

    /** Which chat it is, for the notices of what is ready. */
    String place() {
        return Watch.place(computer.name, project, session);
    }

    @Override
    public View view() {
        return all;
    }

    @Override
    public JSONObject wanted() throws JSONException {
        return Main.asked("chat").put("project", project).put("session", session);
    }

    @Override
    public void show(JSONObject answer) {
        if (answer.has("error")) {
            composer.tell(answer.optString("error"));
            return;
        }
        composer.tell(null);
        JSONArray turns = answer.optJSONArray("turns");
        if (known.isEmpty()) {
            said.removeAllViews();
        }
        String working = null;
        for (int at = 0; turns != null && at < turns.length(); at++) {
            JSONObject turn = turns.optJSONObject(at);
            String id = turn.optString("id");
            String now = turn.toString();
            if (isWorking(turn)) {
                working = id;
            }
            if (now.equals(known.put(id, now))) {
                continue;
            }
            View old = drawn.get(id);
            View next = turn(turn);
            drawn.put(id, next);
            if (old == null) {
                said.addView(next);
            } else {
                int place = said.indexOfChild(old);
                said.removeViewAt(place);
                said.addView(next, place);
            }
        }
        composer.setWorking(working);
    }

    static boolean isWorking(JSONObject turn) {
        JSONArray answers = turn.optJSONArray("answers");
        for (int at = 0; at < answers.length(); at++) {
            if ("working".equals(answers.optJSONObject(at).optString("state"))) {
                return true;
            }
        }
        return false;
    }

    private View turn(JSONObject turn) {
        LinearLayout all = Look.column(main);
        TextView asked = look.text(main, turn.optString("asked"), 16, look.ink);
        asked.setTextIsSelectable(true);
        asked.setBackground(look.plate(look.surface, 0, 16));
        asked.setPadding(look.dp(15), look.dp(10), look.dp(15), look.dp(11));
        LinearLayout.LayoutParams right = look.place(ViewGroup.LayoutParams.WRAP_CONTENT, 0, 44, 18, 0, 6);
        right.gravity = Gravity.END;
        all.addView(asked, right);
        JSONArray answers = turn.optJSONArray("answers");
        for (int at = 0; at < answers.length(); at++) {
            JSONObject answer = answers.optJSONObject(at);
            String state = answer.optString("state");
            int color = look.voice(answer.optString("provider"));
            LinearLayout head = Look.row(main);
            head.addView(look.new Note(main, color, "working".equals(state)), look.small(8));
            TextView who = look.text(main, answer.optString("who"), 14, color);
            who.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
            head.addView(who, look.small(10));
            String how = "working".equals(state) ? main.getString(R.string.is_answering)
                : "failed".equals(state) ? answer.optString("ending")
                : answer.isNull("seconds") ? "" : main.getString(R.string.seconds, Math.round(answer.optDouble("seconds")));
            head.addView(look.text(main, how, 13, "failed".equals(state) ? look.bad : look.muted));
            all.addView(head, look.wide(12, 2));
            String text = answer.optString("said");
            if (!text.isBlank()) {
                TextView prose = look.text(main, Prose.of(text, look), 16.5f, look.ink);
                prose.setTextIsSelectable(true);
                all.addView(prose, look.wide(0, 4));
            }
        }
        return all;
    }

    @Override
    public void lost() {
        composer.tell(main.getString(R.string.lost, computer.called));
    }
}
