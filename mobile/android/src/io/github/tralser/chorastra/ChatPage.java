package io.github.tralser.chorastra;

import android.graphics.Bitmap;
import android.text.TextUtils;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.function.Consumer;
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
    private final Score score;
    private final Singer singer;
    private final Turns turns;
    private final Look.Sign play;
    private String title;
    /** The last thing that was said stays in sight, also when the keyboard comes, unless the user went up to read. */
    private boolean isAtEnd = true;

    ChatPage(Main main, Computer computer, String project, String session, String title) {
        this.main = main;
        this.look = main.look;
        this.computer = computer;
        this.project = project;
        this.session = session;
        this.title = title;
        singer = new Singer(main, this::showSound);
        turns = new Turns(this, singer);
        all = Look.column(main);
        LinearLayout top = Look.row(main);
        top.setPadding(look.dp(6), look.dp(6), look.dp(6), look.dp(2));
        top.addView(look.sign(main, Icon.BACK, look.ink, main.getString(R.string.back), view -> main.back()));
        LinearLayout names = Look.column(main);
        TextView name = look.title(main, title.strip().lines().findFirst().orElse(""), 21);
        name.setSingleLine();
        name.setEllipsize(TextUtils.TruncateAt.END);
        names.addView(name);
        // With several computers it is always clear where this is.
        String place = main.computers.all.size() > 1 ? main.getString(R.string.in_computer, project, computer.called) : project;
        names.addView(look.text(main, place, 13, look.muted));
        top.addView(names, look.place(0, 1, 6, 0, 0, 0));
        play = look.sign(main, Icon.PLAY, look.ink, main.getString(R.string.listen), view -> listen());
        play.setVisibility(View.GONE);
        top.addView(play);
        top.addView(look.sign(main, Icon.DOTS, look.ink, main.getString(R.string.more), view -> more()));
        all.addView(top);
        score = new Score(main, look, this::find);
        all.addView(score);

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
        }, main.draft(computer, project, session));
        all.addView(composer.view);
        said.addView(look.text(main, main.getString(R.string.loading), 16, look.muted));
    }

    /** The answer that is on its way comes to the phone, also if it was asked at the computer. */
    void watch() {
        if (composer.isWorking()) {
            Watch.start(main, computer, project, session, false);
        }
    }

    Composer composer() {
        return composer;
    }

    Main main() {
        return main;
    }

    Computer computer() {
        return computer;
    }

    String project() {
        return project;
    }

    String session() {
        return session;
    }

    /** The page of the changes comes back to this chat. */
    void review(String task, String asked) {
        main.go(new ReviewPage(main, computer, task, asked), () -> main.go(new ChatPage(main, computer, project, session, title)));
    }

    /** Take a question to the screen. */
    private void find(String turn) {
        View found = drawn.get(turn);
        if (found != null) {
            isAtEnd = false;
            scroll.smoothScrollTo(0, found.getTop());
        }
    }

    private void more() {
        JSONObject chat = Main.with(Main.with(new JSONObject(), "project", project), "session", session);
        Main.with(chat, "title", title);
        for (JSONObject one : DayPage.list(main.day(computer), "chats")) {
            if (one.optString("project").equals(project) && one.optString("session").equals(session)) {
                chat = one;
                title = one.optString("title");
            }
        }
        ChatsPage.manage(main, computer, chat);
    }

    /** A picture that went with a question of this chat, no longer than `side`, or null. */
    void see(String picture, int side, Consumer<Bitmap> done) {
        JSONObject asked = Main.with(Main.with(Main.asked("see"), "project", project), "session", session);
        main.line(computer).ask(Main.with(asked, "picture", picture), answer -> {
            String content = answer == null ? "" : answer.optString("picture");
            new Thread(() -> {
                Bitmap opened = Pictures.open(content, side);
                main.runOnUiThread(() -> done.accept(opened));
            }).start();
        });
    }

    private void listen() {
        if (singer.isSinging()) {
            singer.silence();
            return;
        }
        main.say(main.getString(R.string.composing));
        JSONObject asked = Main.with(Main.with(Main.asked("song"), "project", project), "session", session);
        main.line(computer).ask(asked, answer -> {
            if (!main.isShowing(this)) {
                return;
            }
            if (answer == null || answer.has("error")) {
                main.tell(answer == null ? main.getString(R.string.lost, computer.called) : answer.optString("error"));
                return;
            }
            singer.sing(answer.optString("wav"), answer.optDouble("beat"), answer.optInt("columns"));
        });
    }

    /** Something begins to sound, or ends. */
    private void showSound() {
        play.show(singer.isSinging() ? Icon.STOP : Icon.PLAY);
        play.setContentDescription(main.getString(singer.isSinging() ? R.string.stop : R.string.listen));
        turns.showReading();
        follow();
    }

    private void follow() {
        score.sing(singer.now());
        if (singer.isSinging()) {
            all.postDelayed(this::follow, 60);
        }
    }

    @Override
    public void left() {
        singer.end();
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
        JSONArray told = answer.optJSONArray("turns");
        score.show(answer);
        play.setVisibility(told == null || told.length() == 0 ? View.GONE : View.VISIBLE);
        if (known.isEmpty()) {
            said.removeAllViews();
        }
        String working = null;
        for (int at = 0; told != null && at < told.length(); at++) {
            JSONObject turn = told.optJSONObject(at);
            String id = turn.optString("id");
            String now = turn.toString();
            if (isWorking(turn)) {
                working = id;
            }
            if (now.equals(known.put(id, now))) {
                continue;
            }
            View old = drawn.get(id);
            View next = turns.draw(turn);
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

    @Override
    public void lost() {
        composer.tell(main.getString(R.string.lost, computer.called));
    }
}
