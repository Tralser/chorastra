package io.github.tralser.chorastra;

import android.app.KeyguardManager;
import android.graphics.Typeface;
import android.hardware.biometrics.BiometricManager;
import android.hardware.biometrics.BiometricPrompt;
import android.os.CancellationSignal;
import android.os.SystemClock;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.style.BackgroundColorSpan;
import android.text.style.ForegroundColorSpan;
import android.view.View;
import android.view.ViewGroup;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONObject;

/** What an agent changed in its copy, line by line, and what to do with it. Nothing is in the folder of the user until they say so. */
final class ReviewPage implements Main.Page {
    /** Reading the changes is work for the computer, so it is not asked all the time. */
    private static final long EVERY = 15_000;
    /** With more files than these, they begin closed. */
    private static final int OPEN_MAX = 4;

    private final Main main;
    private final Look look;
    private final Computer computer;
    private final String task;
    private final LinearLayout all;
    private final LinearLayout body;
    private final LinearLayout foot;
    private final Set<String> closed = new HashSet<>();
    private final Set<String> out = new HashSet<>();
    private JSONObject now;
    private long askedAt;
    private boolean isBusy;

    ReviewPage(Main main, Computer computer, String task, String asked) {
        this.main = main;
        this.look = main.look;
        this.computer = computer;
        this.task = task;
        all = Look.column(main);
        LinearLayout top = Look.row(main);
        top.setPadding(look.dp(6), look.dp(6), look.dp(20), look.dp(2));
        top.addView(look.sign(main, Icon.BACK, look.ink, main.getString(R.string.back), view -> main.back()));
        LinearLayout names = Look.column(main);
        names.addView(look.title(main, main.getString(R.string.changes), 22));
        TextView what = look.text(main, asked, 13, look.muted);
        what.setSingleLine();
        what.setEllipsize(android.text.TextUtils.TruncateAt.END);
        names.addView(what);
        top.addView(names, look.place(0, 1, 6, 0, 0, 0));
        all.addView(top);
        body = Look.column(main);
        body.setPadding(look.dp(20), look.dp(8), look.dp(20), look.dp(20));
        body.addView(look.text(main, main.getString(R.string.loading), 16, look.muted));
        ScrollView scroll = new ScrollView(main);
        scroll.addView(body);
        all.addView(scroll, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        foot = Look.row(main);
        foot.setBackgroundColor(look.side);
        foot.setPadding(look.dp(16), look.dp(10), look.dp(16), look.dp(10));
        foot.setVisibility(View.GONE);
        all.addView(foot);
    }

    @Override
    public View view() {
        return all;
    }

    @Override
    public JSONObject wanted() {
        long time = SystemClock.uptimeMillis();
        boolean isTesting = now != null && now.optBoolean("testing");
        if (now != null && !isTesting && time - askedAt < EVERY) {
            return null;
        }
        askedAt = time;
        return Main.with(Main.asked("changes"), "task", task);
    }

    @Override
    public void lost() {
        askedAt = 0;
        if (now == null) {
            body.removeAllViews();
            body.addView(look.text(main, main.getString(R.string.lost, computer.called), 16, look.bad));
        }
    }

    @Override
    public void show(JSONObject changes) {
        if (changes.has("error")) {
            body.removeAllViews();
            body.addView(look.text(main, changes.optString("error"), 16, look.bad));
            now = changes;
            return;
        }
        List<JSONObject> files = DayPage.list(changes, "files");
        if (now == null && files.size() > OPEN_MAX) {
            files.forEach(file -> closed.add(file.optString("path")));
        }
        now = changes;
        draw();
    }

    private void draw() {
        body.removeAllViews();
        List<JSONObject> files = DayPage.list(now, "files");
        int plus = files.stream().mapToInt(file -> file.optInt("plus")).sum();
        int minus = files.stream().mapToInt(file -> file.optInt("minus")).sum();
        LinearLayout sums = Look.row(main);
        sums.addView(look.strong(main, main.getResources().getQuantityString(R.plurals.files, files.size(), files.size()), 17, look.ink), look.small(12));
        sums.addView(look.strong(main, "+" + plus, 17, look.ok), look.small(10));
        sums.addView(look.strong(main, "−" + minus, 17, look.bad), look.small(0));
        body.addView(sums);
        body.addView(look.text(main, now.optString("folder"), 13, look.muted), look.wide(2, 8));
        for (JSONObject one : DayPage.list(now, "around")) {
            boolean isBad = one.optBoolean("bad");
            LinearLayout row = Look.row(main);
            row.setGravity(android.view.Gravity.TOP);
            row.addView(look.new Sign(main, isBad ? Icon.CLOSE : Icon.CHECK, isBad ? look.bad : look.ok, 17, 22), look.small(9));
            row.addView(look.text(main, one.optString("said"), 15, isBad ? look.bad : look.ink), look.rest());
            if (!one.optString("detail").isBlank()) {
                row.setBackground(look.plate(0, 0, 10));
                Look.press(row, view -> new Sheet(main, null).view(code(one.optString("detail"))).open());
            }
            body.addView(row, look.wide(3, 3));
        }
        tests();
        boolean canChoose = !now.optBoolean("applied") && !now.optBoolean("discarded") && files.size() > 1;
        files.forEach(file -> file(file, canChoose));
        foot();
    }

    private void tests() {
        JSONObject tests = now.optJSONObject("tests");
        String trouble = now.isNull("trouble") ? "" : now.optString("trouble");
        if (now.optBoolean("testing")) {
            LinearLayout row = Look.row(main);
            row.addView(look.new Note(main, look.star, true), look.small(10));
            row.addView(look.text(main, main.getString(R.string.testing), 15, look.ink));
            body.addView(row, look.wide(4, 4));
        } else if (!trouble.isBlank()) {
            LinearLayout card = look.card(main);
            card.addView(look.text(main, trouble, 15, look.ink));
            if (now.optBoolean("can_test")) {
                card.addView(look.pill(main, main.getString(R.string.test_anyway), false, view -> test(true)), look.wide(10, 0));
            }
            body.addView(card, look.wide(6, 6));
        } else if (tests != null) {
            boolean isGood = tests.optInt("code", 1) == 0 && !tests.isNull("code");
            LinearLayout row = Look.row(main);
            row.setMinimumHeight(look.dp(40));
            row.setBackground(look.plate(0, 0, 10));
            row.addView(look.new Sign(main, isGood ? Icon.CHECK : Icon.CLOSE, isGood ? look.ok : look.bad, 17, 22), look.small(9));
            row.addView(look.text(main, main.getString(isGood ? R.string.tests_pass : R.string.tests_fail), 15, isGood ? look.ok : look.bad), look.rest());
            Look.press(row, view -> new Sheet(main, main.getString(R.string.tests)).view(code(tests.optString("said"))).open());
            body.addView(row);
        }
    }

    private View code(CharSequence said) {
        TextView words = look.text(main, said, 12.5f, look.ink);
        words.setTypeface(Typeface.MONOSPACE);
        words.setTextIsSelectable(true);
        words.setPadding(look.dp(12), look.dp(8), look.dp(12), look.dp(10));
        HorizontalScrollView slide = new HorizontalScrollView(main);
        slide.setFillViewport(true);
        slide.setHorizontalScrollBarEnabled(false);
        slide.addView(words);
        return slide;
    }

    private void file(JSONObject file, boolean canChoose) {
        String path = file.optString("path");
        LinearLayout plate = Look.column(main);
        plate.setBackground(look.plate(look.surface, 0, 14));
        plate.setClipToOutline(true);
        LinearLayout head = Look.row(main);
        head.setPadding(look.dp(canChoose ? 6 : 14), 0, look.dp(14), 0);
        head.setMinimumHeight(look.dp(48));
        if (canChoose) {
            boolean isIn = !out.contains(path);
            Look.Sign sign = look.new Sign(main, Icon.CHECK, isIn ? look.star : look.line(), 19, 40);
            sign.setContentDescription(main.getString(isIn ? R.string.is_in : R.string.is_out, path));
            Look.press(sign, view -> {
                if (!out.remove(path)) {
                    out.add(path);
                }
                draw();
            });
            head.addView(sign);
        }
        int slash = path.lastIndexOf('/');
        LinearLayout names = Look.column(main);
        names.addView(look.strong(main, path.substring(slash + 1), 15, out.contains(path) ? look.muted : look.ink));
        if (slash > 0) {
            names.addView(look.text(main, path.substring(0, slash), 12.5f, look.muted));
        }
        head.addView(names, look.place(0, 1, 0, 6, 8, 6));
        head.addView(look.strong(main, "+" + file.optInt("plus"), 14, look.ok), look.small(8));
        head.addView(look.strong(main, "−" + file.optInt("minus"), 14, look.bad));
        Look.press(head, view -> {
            if (!closed.remove(path)) {
                closed.add(path);
            }
            draw();
        });
        plate.addView(head);
        if (!closed.contains(path)) {
            View lines = code(lines(file));
            lines.setBackgroundColor(look.side);
            plate.addView(lines);
        }
        body.addView(plate, look.wide(8, 2));
    }

    /** Red for what goes and green for what comes, and the sign too, because not everybody sees the difference. */
    private CharSequence lines(JSONObject file) {
        SpannableStringBuilder said = new SpannableStringBuilder();
        if (file.optBoolean("binary")) {
            return main.getString(R.string.not_text);
        }
        for (JSONObject block : DayPage.list(file, "blocks")) {
            int from = said.length();
            said.append(block.optString("header")).append('\n');
            said.setSpan(new ForegroundColorSpan(look.muted), from, said.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            JSONArray lines = block.optJSONArray("lines");
            for (int at = 0; lines != null && at < lines.length(); at++) {
                String line = lines.optString(at);
                int start = said.length();
                said.append(line).append('\n');
                int color = line.startsWith("+") ? look.ok : line.startsWith("-") ? look.bad : 0;
                if (color != 0) {
                    said.setSpan(new BackgroundColorSpan(Look.faint(color, 0.16f)), start, said.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                    said.setSpan(new ForegroundColorSpan(color), start, start + 1, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                }
            }
        }
        if (file.optBoolean("cut")) {
            said.append(main.getString(R.string.cut));
        }
        return said.toString().isBlank() ? main.getString(R.string.no_lines) : said;
    }

    private void foot() {
        foot.removeAllViews();
        foot.setVisibility(View.VISIBLE);
        int files = now.optJSONArray("files").length();
        if (now.optBoolean("discarded")) {
            foot.addView(look.text(main, main.getString(R.string.is_discarded), 15, look.muted));
            return;
        }
        if (now.optBoolean("applied")) {
            foot.addView(look.text(main, main.getString(R.string.is_applied), 15, look.ok), look.rest());
            if (now.optBoolean("undo")) {
                foot.addView(button(R.string.undo, false, () -> prove(R.string.undo, () -> act("undo"))));
            }
            return;
        }
        int wanted = files - out.size();
        TextView apply = button(R.string.apply, true, () -> new Sheet(main, main.getString(R.string.apply_title))
            .about(main.getResources().getQuantityString(R.plurals.apply_about, wanted, wanted, now.optString("folder")))
            .button(main.getString(R.string.apply), true, () -> prove(R.string.apply_title, this::apply))
            .button(main.getString(R.string.cancel), false, () -> {}).open());
        apply.setEnabled(wanted > 0 && !isBusy);
        apply.setAlpha(apply.isEnabled() ? 1 : 0.5f);
        foot.addView(apply, look.place(0, 1, 0, 0, 8, 0));
        foot.addView(button(R.string.test, false, () -> test(false)), look.small(8));
        foot.addView(button(R.string.discard, false, () -> act("discard")));
    }

    private TextView button(int name, boolean isFull, Runnable pressed) {
        return look.pill(main, main.getString(name), isFull, view -> pressed.run());
    }

    private void apply() {
        JSONArray files = new JSONArray();
        DayPage.list(now, "files").stream().map(file -> file.optString("path")).filter(path -> !out.contains(path)).forEach(files::put);
        send(Main.with(about("apply"), "files", files));
    }

    private void act(String what) {
        send(about(what));
    }

    private void test(boolean isSure) {
        send(isSure ? Main.with(about("test"), "confirmed", true) : about("test"));
    }

    private JSONObject about(String what) {
        return Main.with(Main.asked(what), "task", task);
    }

    private void send(JSONObject asked) {
        isBusy = true;
        foot();
        main.act(computer, asked, answer -> {
            isBusy = false;
            askedAt = 0;
            if (!main.isShowing(this)) {
                return;
            }
            if (answer != null && answer.optJSONObject("changes") != null) {
                String said = answer.optString("said");
                if (answer.optBoolean("bad")) {
                    main.tell(said);
                } else if (!said.isBlank()) {
                    main.say(said);
                }
                show(answer.optJSONObject("changes"));
            } else {
                foot();
            }
            main.hurry();
        });
    }

    /** The files of the user change only when whoever holds the phone is its owner. A phone without a lock has nobody to ask. */
    private void prove(int why, Runnable proved) {
        JSONObject day = main.day(computer);
        boolean canDirect = day != null && day.optBoolean("directs");
        if (!canDirect || !main.getSystemService(KeyguardManager.class).isDeviceSecure()) {
            proved.run(); // without leave, the computer says how to give it
            return;
        }
        new BiometricPrompt.Builder(main).setTitle(main.getString(why)).setSubtitle(computer.called)
            .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_WEAK | BiometricManager.Authenticators.DEVICE_CREDENTIAL)
            .build().authenticate(new CancellationSignal(), main.getMainExecutor(), new BiometricPrompt.AuthenticationCallback() {
                @Override
                public void onAuthenticationSucceeded(BiometricPrompt.AuthenticationResult result) {
                    proved.run();
                }

                @Override
                public void onAuthenticationError(int code, CharSequence said) {
                    if (code != BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED && code != BiometricPrompt.BIOMETRIC_ERROR_CANCELED) {
                        main.tell(said.toString());
                    }
                }
            });
    }
}
