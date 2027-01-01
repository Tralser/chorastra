package io.github.tralser.chorastra;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.app.Dialog;
import android.graphics.Bitmap;
import android.text.format.DateUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONObject;

/** The turns of a chat: what was asked, what each AI said, and what can be done with it. */
final class Turns {
    /** What takes longer than this is told in minutes. */
    private static final int MINUTE = 60;

    private final ChatPage page;
    private final Main main;
    private final Look look;
    private final Singer singer;
    /** The button that reads each answer aloud. */
    private final Map<String, Look.Sign> readers = new HashMap<>();
    /** The checks and the steps that the user takes out, which stay out when the turn is drawn again. */
    private final Map<String, Set<Integer>> left = new HashMap<>();

    /** The side of a picture that is seen whole. */
    private static final int WHOLE = 2000;
    /** The pictures that arrived, null when one cannot be seen, and where the others are going to be. */
    private final Map<String, Bitmap> seen = new HashMap<>();
    private final Map<String, List<ImageView>> waiting = new HashMap<>();

    Turns(ChatPage page, Singer singer) {
        this.page = page;
        this.singer = singer;
        main = page.main();
        look = main.look;
    }

    /** What went with the question. Each one is asked for once, and the turn can be drawn again meanwhile. */
    private void pictures(LinearLayout all, JSONArray names) {
        if (names == null || names.length() == 0) {
            return;
        }
        LinearLayout row = new LinearLayout(main);
        LinearLayout.LayoutParams right = look.place(ViewGroup.LayoutParams.WRAP_CONTENT, 0, 0, 0, 0, 6);
        right.gravity = Gravity.END;
        all.addView(row, right);
        for (int at = 0; at < names.length(); at++) {
            String name = names.optString(at);
            ImageView view = new ImageView(main);
            view.setScaleType(ImageView.ScaleType.CENTER_CROP);
            view.setBackground(look.plate(look.surface, 0, 14));
            view.setClipToOutline(true);
            view.setContentDescription(main.getString(R.string.sent_picture));
            LinearLayout.LayoutParams room = new LinearLayout.LayoutParams(look.dp(84), look.dp(84));
            room.setMargins(look.dp(6), 0, 0, 0);
            Look.press(view, pressed -> page.see(name, WHOLE, this::whole));
            row.addView(view, room);
            if (seen.containsKey(name)) {
                view.setImageBitmap(seen.get(name));
                continue;
            }
            waiting.computeIfAbsent(name, any -> new ArrayList<>()).add(view);
            if (waiting.get(name).size() == 1) {
                page.see(name, 2 * look.dp(84), picture -> {
                    seen.put(name, picture);
                    waiting.remove(name).forEach(one -> one.setImageBitmap(picture));
                });
            }
        }
    }

    /** A picture over the whole screen, until it is pressed. */
    private void whole(Bitmap picture) {
        if (picture == null || main.isFinishing()) {
            return;
        }
        Dialog dialog = new Dialog(main, android.R.style.Theme_Black_NoTitleBar_Fullscreen);
        ImageView view = new ImageView(main);
        view.setImageBitmap(picture);
        view.setContentDescription(main.getString(R.string.sent_picture));
        Look.press(view, pressed -> dialog.dismiss());
        dialog.setContentView(view);
        dialog.show();
    }

    View draw(JSONObject turn) {
        LinearLayout all = Look.column(main);
        if (turn.optBoolean("own", true) && !turn.optString("asked").isBlank()) {
            TextView asked = look.text(main, turn.optString("asked"), 16, look.ink);
            asked.setTextIsSelectable(true);
            asked.setBackground(look.plate(look.surface, 0, 18));
            asked.setPadding(look.dp(15), look.dp(10), look.dp(15), look.dp(11));
            LinearLayout.LayoutParams right = look.place(ViewGroup.LayoutParams.WRAP_CONTENT, 0, 44, 18, 0, 6);
            right.gravity = Gravity.END;
            all.addView(asked, right);
            pictures(all, turn.optJSONArray("pictures"));
        }
        for (JSONObject answer : DayPage.list(turn, "answers")) {
            answer(all, turn, answer);
        }
        JSONObject plan = turn.optJSONObject("plan");
        if (plan != null && !ChatPage.isWorking(turn)) {
            plan(all, turn, plan);
        }
        JSONObject deal = turn.optJSONObject("deal");
        if (deal != null && !ChatPage.isWorking(turn)) {
            deal(all, turn, deal);
        }
        if (turn.optBoolean("agent") && !ChatPage.isWorking(turn)) {
            work(all, turn, deal);
        }
        for (JSONObject note : DayPage.list(turn, "proposals")) {
            note(all, note);
        }
        return all;
    }

    private void answer(LinearLayout all, JSONObject turn, JSONObject answer) {
        String state = answer.optString("state");
        boolean isFailed = state.equals("failed");
        int color = look.voice(answer.optString("provider"));
        LinearLayout head = Look.row(main);
        head.addView(look.new Note(main, color, state.equals("working")), look.small(8));
        head.addView(look.strong(main, answer.optString("title", answer.optString("who")), 14.5f, isFailed ? look.bad : color), look.rest());
        long seconds = Math.round(answer.optDouble("seconds", 0));
        if (state.equals("done") && seconds > 0) {
            String took = seconds < MINUTE ? main.getString(R.string.seconds, seconds) : DateUtils.formatElapsedTime(seconds);
            head.addView(look.text(main, took, 13, look.muted));
        }
        all.addView(head, look.wide(14, 4));
        if (isFailed) {
            all.addView(look.text(main, answer.optString("ending"), 14.5f, look.bad), look.wide(0, 4));
        }
        String said = answer.optString("said");
        // The steps and the checks are below, and say the same.
        JSONObject plan = turn.optJSONObject("plan");
        boolean isBelow = plan != null && plan.optJSONArray("steps").length() > 0 || turn.optBoolean("proposal") && turn.optJSONObject("deal") != null;
        if (said.isBlank() || isBelow && state.equals("done")) {
            return;
        }
        all.addView(Prose.view(main, said));
        seal(all, answer);
        if (state.equals("done")) {
            signs(all, turn, answer, said);
        }
    }

    /** What the computer checked by itself: the sums, the files and the quotes. */
    private void seal(LinearLayout all, JSONObject answer) {
        if (!answer.isNull("right")) {
            line(all, Icon.CHECK, look.ok, answer.optString("right"));
        }
        JSONArray wrong = answer.optJSONArray("wrong");
        for (int at = 0; wrong != null && at < wrong.length(); at++) {
            line(all, Icon.CLOSE, look.bad, wrong.optString(at));
        }
    }

    private void line(LinearLayout all, Icon icon, int color, String said) {
        LinearLayout row = Look.row(main);
        row.setGravity(Gravity.TOP);
        row.addView(look.new Sign(main, icon, color, 16, 20), look.small(7));
        row.addView(look.text(main, said, 14, icon == Icon.CHECK ? look.muted : color), look.rest());
        all.addView(row, look.wide(1, 3));
    }

    private void signs(LinearLayout all, JSONObject turn, JSONObject answer, String said) {
        LinearLayout row = Look.row(main);
        String id = answer.optString("id");
        row.addView(small(Icon.COPY, R.string.copy, view -> {
            main.getSystemService(ClipboardManager.class).setPrimaryClip(ClipData.newPlainText("Chorastra", said));
            view.performHapticFeedback(android.view.HapticFeedbackConstants.CONFIRM);
        }));
        Look.Sign read = small(Icon.SPEAK, R.string.read_aloud, view -> {
            if (singer.isReading(id)) {
                singer.silence();
            } else {
                singer.read(id, said);
            }
        });
        readers.put(id, read);
        row.addView(read);
        row.addView(small(Icon.SHARE, R.string.share, view -> {
            Intent share = new Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, said);
            main.startActivity(Intent.createChooser(share, null));
        }));
        row.addView(small(Icon.DOTS, R.string.more, view -> more(turn, answer)));
        if (!answer.isNull("good")) {
            boolean isGood = answer.optBoolean("good");
            row.addView(look.text(main, main.getString(isGood ? R.string.was_right : R.string.was_wrong), 13, isGood ? look.ok : look.bad),
                look.place(ViewGroup.LayoutParams.WRAP_CONTENT, 0, 6, 0, 0, 0));
        }
        all.addView(row, look.place(ViewGroup.LayoutParams.MATCH_PARENT, 0, -10, -2, 0, 0));
    }

    private Look.Sign small(Icon icon, int name, View.OnClickListener pressed) {
        Look.Sign sign = look.new Sign(main, icon, look.muted, 19, 42);
        sign.setContentDescription(main.getString(name));
        sign.setTooltipText(main.getString(name));
        sign.setBackground(look.plate(0, 0, 21));
        Look.press(sign, pressed);
        return sign;
    }

    /** The one that is read has a sign to be quiet. */
    void showReading() {
        readers.forEach((id, sign) -> {
            boolean isRead = singer.isReading(id);
            sign.show(isRead ? Icon.STOP : Icon.SPEAK);
            sign.paint(isRead ? look.star : look.muted);
        });
    }

    /** What is wanted now and then: another opinion, and whether it was right. */
    private void more(JSONObject turn, JSONObject answer) {
        Sheet sheet = new Sheet(main, null);
        boolean isAsked = turn.optBoolean("question");
        if (isAsked) {
            sheet.choice(Icon.CHECK, main.getString(R.string.it_is_right), main.getString(R.string.verdict_about), () -> judge(turn, answer, true));
            sheet.choice(Icon.CLOSE, main.getString(R.string.it_is_wrong), null, () -> judge(turn, answer, false));
            for (JSONObject voice : DayPage.list(main.day(page.computer()), "voices")) {
                if (voice.optBoolean("can") && !voice.optString("name").equals(answer.optString("provider"))) {
                    sheet.choice(look.new Note(main, look.voice(voice.optString("name")), false),
                        main.getString(R.string.opinion_of, voice.optString("shown")), null, () -> consult(turn, voice.optString("name"), true));
                }
            }
        }
        if (turn.optJSONArray("answers").length() > 1) {
            sheet.choice(Icon.CHORD, main.getString(R.string.join), main.getString(R.string.join_about), () -> consult(turn, "", false));
        }
        long at = (long) (turn.optDouble("at", 0) * 1000);
        String when = DateUtils.formatDateTime(main, at, DateUtils.FORMAT_SHOW_DATE | DateUtils.FORMAT_SHOW_TIME | DateUtils.FORMAT_ABBREV_ALL);
        String tokens = answer.optLong("tokens") > 0 ? main.getString(R.string.tokens, String.format("%,d", answer.optLong("tokens"))) : "";
        sheet.about(String.join("\n", List.of(answer.optString("who") + " " + answer.optString("model"), when, tokens)).strip()).open();
    }

    private void judge(JSONObject turn, JSONObject answer, boolean isGood) {
        JSONObject asked = Main.with(Main.with(Main.asked("judge"), "task", turn.optString("id")), "attempt", answer.optString("id"));
        main.act(page.computer(), Main.with(asked, "wanted", isGood));
    }

    private void consult(JSONObject turn, String by, boolean isCritique) {
        String who = by;
        for (JSONObject voice : DayPage.list(main.day(page.computer()), "voices")) {
            who = who.isEmpty() && voice.optBoolean("can") ? voice.optString("name") : who;
        }
        JSONObject asked = Main.with(Main.with(Main.asked("consult"), "task", turn.optString("id")), "by", who);
        main.act(page.computer(), Main.with(asked, "critique", isCritique), done -> {
            if (done != null) {
                page.watch();
            }
        });
    }

    /** What the user takes out of a list, by its number. */
    private View check(String turn, int number, String said, Runnable changed) {
        Set<Integer> out = left.computeIfAbsent(turn, key -> new HashSet<>());
        LinearLayout row = Look.row(main);
        row.setGravity(Gravity.TOP);
        row.setPadding(0, look.dp(6), 0, look.dp(6));
        row.setBackground(look.plate(0, 0, 10));
        Look.Sign sign = look.new Sign(main, Icon.CHECK, look.star, 18, 24);
        sign.setBackground(look.plate(0, look.line(), 7));
        TextView words = look.text(main, said, 15.5f, look.ink);
        Runnable show = () -> {
            boolean isIn = !out.contains(number);
            sign.paint(isIn ? look.star : 0);
            words.setTextColor(isIn ? look.ink : look.muted);
            row.setSelected(isIn);
            row.setContentDescription(main.getString(isIn ? R.string.is_in : R.string.is_out, said));
            changed.run();
        };
        row.addView(sign, look.small(12));
        row.addView(words, look.rest());
        Look.press(row, view -> {
            if (!out.remove(number)) {
                out.add(number);
            }
            show.run();
        });
        show.run();
        return row;
    }

    private void plan(LinearLayout all, JSONObject turn, JSONObject plan) {
        List<JSONObject> steps = DayPage.list(plan, "steps");
        if (steps.isEmpty()) {
            return;
        }
        LinearLayout card = look.card(main);
        Set<Integer> can = new HashSet<>();
        JSONArray wait = plan.optJSONArray("left");
        for (int at = 0; wait != null && at < wait.length(); at++) {
            can.add(wait.optInt(at));
        }
        String id = turn.optString("id");
        boolean isOpen = plan.optBoolean("last", true) && !plan.optBoolean("running") && !can.isEmpty();
        TextView go = look.pill(main, "", true, view -> run(turn, can));
        Runnable count = () -> {
            int wanted = can.size() - (int) left.getOrDefault(id, Set.of()).stream().filter(can::contains).count();
            go.setText(main.getResources().getQuantityString(R.plurals.run_steps, wanted, wanted));
            go.setEnabled(wanted > 0);
            go.setAlpha(wanted > 0 ? 1 : 0.5f);
        };
        for (JSONObject step : steps) {
            int number = step.optInt("n");
            String said = main.getString(step.optBoolean("edits") ? R.string.step_edits : R.string.step_answers, step.optString("who"), step.optString("task"));
            if (isOpen && can.contains(number)) {
                card.addView(check(id, number, said, count));
                continue;
            }
            LinearLayout row = Look.row(main);
            row.setGravity(Gravity.TOP);
            String state = step.isNull("state") ? "" : step.optString("state");
            View sign = state.equals("working") ? look.new Note(main, look.voice(step.optString("provider")), true)
                : look.new Sign(main, state.equals("done") ? Icon.CHECK : state.equals("failed") ? Icon.CLOSE : Icon.CLOCK,
                    state.equals("done") ? look.ok : state.equals("failed") ? look.bad : look.muted, 18, 24);
            row.addView(sign, look.small(12));
            LinearLayout words = Look.column(main);
            words.addView(look.text(main, said, 15.5f, look.ink));
            if (!step.isNull("trouble")) {
                words.addView(look.text(main, step.optString("trouble"), 13.5f, look.bad));
            }
            row.addView(words, look.rest());
            card.addView(row, look.wide(6, 6));
        }
        JSONArray risks = plan.optJSONArray("risks");
        for (int at = 0; risks != null && at < risks.length(); at++) {
            card.addView(look.text(main, risks.optString(at), 13.5f, look.muted), look.wide(3, 0));
        }
        if (isOpen) {
            count.run();
            card.addView(go, look.wide(12, 0));
        }
        all.addView(card, look.wide(4, 6));
    }

    private void run(JSONObject turn, Set<Integer> can) {
        JSONArray steps = new JSONArray();
        Set<Integer> out = left.getOrDefault(turn.optString("id"), Set.of());
        can.stream().sorted().filter(step -> !out.contains(step)).forEach(steps::put);
        JSONObject asked = Main.with(Main.with(Main.asked("run"), "project", page.project()), "task", turn.optString("id"));
        begin(Main.with(asked, "steps", steps));
    }

    /** Set somebody to work, and tell when they end. */
    private void begin(JSONObject asked) {
        main.act(page.computer(), asked, done -> {
            if (done != null) {
                main.watch(page.computer(), page.project(), page.session());
            }
        });
    }

    /** The checks that somebody wrote before the work, and how each one ended. */
    private void deal(LinearLayout all, JSONObject turn, JSONObject deal) {
        List<JSONObject> checks = DayPage.list(deal, "checks");
        if (checks.isEmpty()) {
            return;
        }
        String id = turn.optString("id");
        LinearLayout card = look.card(main);
        boolean isOpen = turn.optBoolean("proposal") && turn.isNull("fate");
        for (int at = 0; at < checks.size(); at++) {
            JSONObject check = checks.get(at);
            if (isOpen) {
                card.addView(check(id, at + 1, check.optString("says"), () -> {}));
                continue;
            }
            String mark = check.isNull("mark") ? "" : check.optString("mark");
            line(card, mark.equals("kept") ? Icon.CHECK : mark.isEmpty() ? Icon.CLOCK : Icon.CLOSE,
                mark.equals("kept") ? look.ok : mark.isEmpty() ? look.muted : look.bad, check.optString("says"));
            if (!check.isNull("doubt")) {
                card.addView(look.text(main, check.optString("doubt"), 13.5f, look.muted), look.wide(0, 4));
            }
        }
        if (isOpen) {
            card.addView(look.pill(main, main.getString(R.string.deal_done), true, view -> {
                Set<Integer> out = left.getOrDefault(id, Set.of());
                if (out.size() == checks.size()) {
                    main.tell(main.getString(R.string.deal_empty));
                    return;
                }
                begin(Main.with(Main.with(Main.asked("approve"), "task", id), "without", new JSONArray(out)));
            }), look.wide(12, 0));
        }
        all.addView(card, look.wide(4, 6));
    }

    /** What an agent left: a plan to approve, or changes to look at. */
    private void work(LinearLayout all, JSONObject turn, JSONObject deal) {
        List<JSONObject> answers = DayPage.list(turn, "answers");
        boolean isDone = !answers.isEmpty() && answers.get(answers.size() - 1).optString("state").equals("done");
        String id = turn.optString("id");
        boolean isOpen = turn.isNull("fate");
        LinearLayout row = Look.row(main);
        if (turn.optBoolean("proposal")) {
            if (deal == null && isOpen && isDone) {
                row.addView(look.pill(main, main.getString(R.string.approve), true, view -> begin(Main.with(Main.asked("approve"), "task", id))));
            }
        } else if (isDone) {
            row.addView(look.pill(main, main.getString(R.string.review), isOpen, view -> page.review(id, turn.optString("asked"))), look.small(12));
        }
        if (!isOpen) {
            row.addView(look.text(main, turn.optString("fate"), 14, look.muted));
        }
        if (row.getChildCount() > 0) {
            all.addView(row, look.wide(6, 6));
        }
    }

    /** Something that a model wants to be remembered. */
    private void note(LinearLayout all, JSONObject note) {
        LinearLayout card = look.card(main);
        card.addView(look.strong(main, main.getString(R.string.to_remember), 14, look.star), look.wide(0, 3));
        card.addView(look.text(main, note.optString("text"), 15.5f, look.ink));
        if (note.isNull("kept")) {
            LinearLayout row = Look.row(main);
            row.addView(look.chip(main, main.getString(R.string.keep), true, view -> remember(note, true)), look.small(8));
            row.addView(look.chip(main, main.getString(R.string.do_not_keep), false, view -> remember(note, false)));
            card.addView(row, look.wide(10, 0));
        } else {
            card.addView(look.text(main, main.getString(note.optBoolean("kept") ? R.string.kept : R.string.not_kept), 13.5f, look.muted), look.wide(6, 0));
        }
        all.addView(card, look.wide(8, 6));
    }

    private void remember(JSONObject note, boolean isWanted) {
        main.act(page.computer(), Main.with(Main.with(Main.asked("remember"), "id", note.optLong("id")), "wanted", isWanted));
    }
}
