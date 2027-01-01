package io.github.tralser.chorastra;

import android.text.Editable;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.view.HapticFeedbackConstants;
import android.view.View;
import android.widget.EditText;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONObject;

/** Every chat of the computer: find one, put them in order, and bring the ones that were begun with another program. */
final class ChatsPage extends DayPage {
    /** What is written has to stay still for this long before the computer looks inside the chats. */
    private static final long PAUSE = 450;
    private static final int LETTERS = 3;

    private final EditText words;
    private final LinearLayout filters;
    private String project = "";
    /** What the computer found inside the chats, and for which words. */
    private List<JSONObject> found = List.of();
    private String foundFor = "";

    ChatsPage(Main main) {
        super(main);
        words = look.field(main);
        words.setSingleLine();
        words.setHint(R.string.find);
        words.addTextChangedListener(new TextWatcher() {
            @Override
            public void beforeTextChanged(CharSequence text, int start, int count, int after) {}

            @Override
            public void onTextChanged(CharSequence text, int start, int before, int count) {}

            @Override
            public void afterTextChanged(Editable text) {
                again();
                words.removeCallbacks(ChatsPage.this::find);
                words.postDelayed(ChatsPage.this::find, PAUSE);
            }
        });
        filters = Look.row(main);
        filters.setPadding(look.dp(20), 0, look.dp(14), 0);
        HorizontalScrollView slide = new HorizontalScrollView(main);
        slide.setHorizontalScrollBarEnabled(false);
        slide.addView(filters);
        LinearLayout tops = Look.column(main);
        tops.addView(heading(main.getString(R.string.chats), look.sign(main, Icon.BRING, look.ink, main.getString(R.string.bring), view -> bring())));
        tops.addView(words, look.place(LinearLayout.LayoutParams.MATCH_PARENT, 0, 20, 6, 20, 10));
        tops.addView(slide, look.wide(0, 4));
        begin(tops);
    }

    private String wanted(EditText field) {
        return field.getText().toString().strip().toLowerCase(Locale.getDefault());
    }

    private void again() {
        if (main.day(computer) != null) {
            show(main.day(computer));
        }
    }

    /** What was said in the chats, which only the computer has. */
    private void find() {
        String now = wanted(words);
        if (now.length() < LETTERS || now.equals(foundFor)) {
            return;
        }
        main.line(computer).ask(Main.with(Main.asked("find"), "words", now), answer -> {
            if (answer != null && answer.has("found") && now.equals(wanted(words))) {
                foundFor = now;
                found = list(answer, "found");
                again();
            }
        });
    }

    @Override
    void draw(JSONObject day) {
        List<JSONObject> chats = chats(day);
        filters(chats);
        String now = wanted(words);
        Set<String> shown = new LinkedHashSet<>();
        for (boolean isPinned : new boolean[] {true, false}) {
            for (JSONObject chat : chats) {
                String all = (chat.optString("project") + " " + chat.optString("title")).toLowerCase(Locale.getDefault());
                boolean isWanted = (project.isEmpty() || project.equals(chat.optString("project"))) && all.contains(now);
                if (isWanted && chat.optBoolean("pinned") == isPinned) {
                    shown.add(chat.optString("project") + "\n" + chat.optString("session"));
                    body.addView(line(this, chat));
                }
            }
        }
        if (now.length() >= LETTERS && now.equals(foundFor)) {
            inside(shown);
        }
        if (body.getChildCount() == 0) {
            body.addView(look.text(main, main.getString(now.isEmpty() ? R.string.first_about : R.string.nothing_found), 16, look.muted), look.wide(20, 0));
        }
    }

    /** The chats that say it, and are not already above by their name. */
    private void inside(Set<String> shown) {
        boolean isFirst = true;
        for (JSONObject hit : found) {
            boolean isWanted = project.isEmpty() || project.equals(hit.optString("project"));
            if (hit.optString("session").isEmpty() || !isWanted || !shown.add(hit.optString("project") + "\n" + hit.optString("session"))) {
                continue;
            }
            if (isFirst) {
                title(R.string.said_in);
                isFirst = false;
            }
            LinearLayout row = Look.column(main);
            row.setPadding(0, look.dp(8), 0, look.dp(8));
            row.setBackground(look.plate(0, 0, 12));
            TextView text = look.text(main, hit.optString("text"), 15.5f, look.ink);
            text.setMaxLines(3);
            text.setEllipsize(TextUtils.TruncateAt.END);
            row.addView(text);
            row.addView(look.text(main, hit.optString("project"), 13, look.muted));
            Look.press(row, view -> open(hit, hit.optString("project")));
            body.addView(row);
        }
    }

    private void filters(List<JSONObject> chats) {
        Set<String> projects = new LinkedHashSet<>();
        chats.forEach(chat -> projects.add(chat.optString("project")));
        filters.removeAllViews();
        if (projects.size() < 2) {
            return;
        }
        filters.addView(filter("", main.getString(R.string.all_projects)), look.small(6));
        projects.forEach(name -> filters.addView(filter(name, name), look.small(6)));
    }

    private View filter(String name, String shown) {
        return look.chip(main, shown, name.equals(project), view -> {
            project = name;
            again();
        });
    }

    /** A chat, with the stars of its project. Held, it says what can be done with it. */
    static View line(DayPage page, JSONObject chat) {
        Main main = page.main;
        Look look = page.look;
        LinearLayout row = Look.row(main);
        row.setMinimumHeight(look.dp(62));
        row.setBackground(look.plate(0, 0, 14));
        boolean isBusy = chat.optBoolean("busy");
        row.addView(look.new Stars(main, chat.optString("project"), isBusy ? look.star : look.muted, 34), look.small(14));
        TextView title = look.text(main, chat.optString("title"), 17, look.ink);
        title.setSingleLine();
        title.setEllipsize(TextUtils.TruncateAt.END);
        LinearLayout names = Look.column(main);
        names.addView(title);
        names.addView(look.text(main, main.getString(R.string.project_when, chat.optString("project"), ago(main, chat.optDouble("last", 0))), 13, look.muted));
        row.addView(names, look.place(0, 1, 0, 6, 8, 6));
        if (isBusy) {
            row.addView(look.new Note(main, look.star, true), look.small(6));
        } else if (chat.optBoolean("pinned")) {
            row.addView(look.new Sign(main, Icon.PIN, look.muted, 17, 24));
        }
        Look.press(row, view -> page.open(chat, chat.optString("title")));
        row.setOnLongClickListener(view -> {
            view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
            manage(main, page.computer, chat);
            return true;
        });
        return row;
    }

    static void manage(Main main, Computer computer, JSONObject chat) {
        boolean isPinned = chat.optBoolean("pinned");
        String title = chat.optString("title");
        new Sheet(main, title)
            .choice(Icon.PIN, main.getString(isPinned ? R.string.unpin : R.string.pin), null, () -> file(main, computer, chat, "pinned", !isPinned))
            .choice(Icon.PEN, main.getString(R.string.rename), null,
                () -> main.write(main.getString(R.string.rename), title, name -> file(main, computer, chat, "title", name)))
            .choice(Icon.ARCHIVE, main.getString(R.string.archive), main.getString(R.string.archive_about),
                () -> file(main, computer, chat, "archived", true))
            .open();
    }

    private static void file(Main main, Computer computer, JSONObject chat, String what, Object value) {
        main.act(computer, Main.with(about(chat, "file"), what, value));
    }

    private static JSONObject about(JSONObject chat, String what) {
        return Main.with(Main.with(Main.asked(what), "project", chat.optString("project")), "session", chat.optString("session"));
    }

    /** The conversations with Codex and Claude Code, to go on with one of them here. */
    private void bring() {
        if (computer == null) {
            return;
        }
        main.say(main.getString(R.string.looking_for_chats));
        main.line(computer).ask(Main.asked("elsewhere"), answer -> {
            if (main.isDestroyed()) {
                return;
            }
            JSONArray told = answer == null ? null : answer.optJSONArray("told");
            if (told == null || told.length() == 0) {
                main.tell(answer != null && answer.has("error") ? answer.optString("error") : main.getString(R.string.bring_nothing));
                return;
            }
            Sheet sheet = new Sheet(main, main.getString(R.string.bring)).about(main.getString(R.string.bring_about));
            for (JSONObject one : list(answer, "told")) {
                String who = one.optString("client");
                String about = main.getString(R.string.project_when, one.optString("folder").replaceAll(".*[/\\\\]", ""), ago(main, one.optDouble("at", 0)));
                sheet.choice(look.new Note(main, look.voice(who), false), one.optString("title"), about, () -> into(one));
            }
            sheet.open();
        });
    }

    private void into(JSONObject one) {
        Set<String> projects = new LinkedHashSet<>();
        chats(main.day(computer)).forEach(chat -> projects.add(chat.optString("project")));
        if (projects.isEmpty()) {
            projects.add("general");
        }
        Sheet sheet = new Sheet(main, main.getString(R.string.project_title));
        for (String name : projects) {
            sheet.choice(look.new Stars(main, name, look.muted, 30), name, null, () -> {
                JSONObject asked = Main.with(Main.with(Main.asked("bring"), "project", name), "id", one.optString("id"));
                main.act(computer, asked, done -> {
                    if (done != null) {
                        main.go(new ChatPage(main, computer, name, done.optString("session"), one.optString("title")));
                    }
                });
            });
        }
        sheet.open();
    }
}
