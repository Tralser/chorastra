package io.github.tralser.chorastra;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Insets;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.widget.EditText;
import android.widget.Toast;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.window.OnBackInvokedDispatcher;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.function.Consumer;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** The only window of the app: its four sections, a chat, the changes of an agent, or the camera to connect a computer. */
public final class Main extends Activity {
    /** What a page needs to know of its computer, again and again while it is seen. */
    interface Page {
        View view();

        JSONObject wanted() throws JSONException;

        void show(JSONObject answer);

        /** The computer could not be found. */
        void lost();

        /** Another page takes its place. */
        default void left() {}

        /** The keyboard takes half of the screen, or gives it back. */
        default void typing(boolean isTyping) {}

        /** Its first view goes under the bar of the hour, and leaves the room for it. */
        default View top() {
            return null;
        }
    }

    /** The places of the bar below. */
    enum Section {
        ASK(Icon.ASK, R.string.section_ask),
        CHATS(Icon.CHATS, R.string.chats),
        TODAY(Icon.TODAY, R.string.today_title),
        QUOTAS(Icon.QUOTAS, R.string.quotas);

        final Icon icon;
        final int name;

        Section(Icon icon, int name) {
            this.icon = icon;
            this.name = name;
        }
    }

    private static final int CAMERA = 1;
    private static final int NOTICES = 2;
    private static final int PICTURE = 3;
    private static final int PHOTO = 4;
    private static final long EVERY = 1400;
    private static final long OTHERS_EVERY = 12_000;

    Look look;
    Computers computers;
    /** What each computer said last of how it is, to see it at once when it is chosen. */
    final Map<Computer, JSONObject> days = new HashMap<>();
    final Map<Computer, Boolean> isHere = new HashMap<>();
    /** Where the user wants to ask, in each computer. */
    final Map<Computer, String> projects = new HashMap<>();
    /** What is being written in each chat, which is still there after looking at something else. */
    final Map<String, Composer.Draft> drafts = new HashMap<>();
    private final Map<Computer, Line> lines = new HashMap<>();
    private final Handler clock = new Handler(Looper.getMainLooper());
    private FrameLayout root;
    private LinearLayout column;
    private FrameLayout frame;
    private Bar bar;
    private Sheet sheet;
    private Page page;
    private Section section = Section.ASK;
    /** The chat or the section to go back to. */
    private Runnable before = this::home;
    private Pictures pictures;
    private int hourBar;
    private String seen;
    private boolean isAsking;
    private boolean isSeen;
    private long othersAt;
    private boolean isBackOurs;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        look = new Look(this);
        computers = new Computers(this);
        pictures = new Pictures(this);
        frame = new FrameLayout(this);
        frame.setBackgroundColor(look.ground);
        bar = new Bar(this, this::go);
        column = Look.column(this);
        column.addView(frame, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        column.addView(bar);
        root = new FrameLayout(this);
        root.setBackgroundColor(look.side);
        root.addView(column);
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            Insets bars = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.ime() | WindowInsets.Type.displayCutout());
            root.setPadding(bars.left, 0, bars.right, bars.bottom);
            hourBar = bars.top;
            boolean isTyping = insets.isVisible(WindowInsets.Type.ime());
            bar.typing(isTyping);
            if (page != null) {
                makeRoom();
                page.typing(isTyping);
            }
            return WindowInsets.CONSUMED;
        });
        fillWindow();
        setContentView(root);
        int bright = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
        getWindow().getInsetsController().setSystemBarsAppearance(look.isLight ? bright : 0, bright);
        home();
        // Android gives the same one again when the app comes back from the recent ones.
        if (state == null && (getIntent().getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) == 0) {
            open(getIntent());
        }
    }

    /** Since Android 15 every app fills the window, and there is nothing to ask for. */
    @SuppressWarnings("deprecation")
    private void fillWindow() {
        getWindow().setDecorFitsSystemWindows(false);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        open(intent);
    }

    /** A notice, a shortcut or the widget was pressed, or another app sent something. */
    private void open(Intent intent) {
        String action = String.valueOf(intent.getAction());
        if (intent.hasExtra("session")) {
            Watch.open(intent, this);
        } else if (intent.hasExtra("section")) {
            go(Section.valueOf(intent.getStringExtra("section")));
        } else if (action.equals(Intent.ACTION_SEND) || action.equals(Intent.ACTION_PROCESS_TEXT)) {
            receive(intent);
        } else if (action.equals(Intent.ACTION_VIEW)) {
            // The code could be of anybody, so the user has to say yes.
            Line.Invite invite = Line.Invite.of(intent.getDataString());
            if (invite != null && !computers.isUsed(invite)) {
                new Sheet(this, getString(R.string.connect_title)).about(getString(R.string.connect_sure, String.join(", ", invite.addresses)))
                    .button(getString(R.string.connect), true, () -> connect(invite)).button(getString(R.string.cancel), false, () -> {}).open();
            }
        }
    }

    /** What another app shares is ready to be asked about, and nothing goes out until the user sends it. */
    private void receive(Intent intent) {
        if (computers.now() == null) {
            return;
        }
        CharSequence text = intent.getCharSequenceExtra(
            Intent.ACTION_PROCESS_TEXT.equals(intent.getAction()) ? Intent.EXTRA_PROCESS_TEXT : Intent.EXTRA_TEXT);
        Composer.Draft draft = draft(computers.now(), "", "");
        if (text != null) {
            draft.text = (draft.text.isBlank() ? "" : draft.text + "\n\n") + "\n\n" + text.toString().strip();
            draft.isAtStart = true;
        }
        home();
        android.net.Uri picture = intent.getParcelableExtra(Intent.EXTRA_STREAM, android.net.Uri.class);
        if (picture != null && page instanceof AskPage ask) {
            ask.composer().add(picture);
        }
    }

    Composer.Draft draft(Computer computer, String project, String session) {
        return drafts.computeIfAbsent(Watch.place(computer.name, project, session), place -> {
            Composer.Draft draft = new Composer.Draft();
            draft.text = getSharedPreferences("drafts", MODE_PRIVATE).getString(place, "");
            return draft;
        });
    }

    /** What is half written is still there when Android closes the app. */
    private void keepDrafts() {
        android.content.SharedPreferences.Editor kept = getSharedPreferences("drafts", MODE_PRIVATE).edit();
        drafts.forEach((place, draft) -> {
            if (draft.text.isBlank()) {
                kept.remove(place);
            } else {
                kept.putString(place, draft.text);
            }
        });
        kept.apply();
    }

    @Override
    protected void onStart() {
        super.onStart();
        isSeen = true;
        tellSeen();
        othersAt = 0;
        clock.post(this::ask);
    }

    /** What was asked at the computer and is still at work comes to the phone too. */
    @Override
    protected void onPause() {
        super.onPause();
        keepDrafts();
        if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            return;
        }
        if (page instanceof ChatPage chat) {
            chat.watch();
        }
        days.forEach((computer, day) -> {
            JSONArray working = day.optJSONArray("working");
            for (int at = 0; Boolean.TRUE.equals(isHere.get(computer)) && working != null && at < working.length(); at++) {
                JSONObject one = working.optJSONObject(at);
                Watch.start(this, computer, one.optString("project"), one.optString("session"), false);
            }
        });
    }

    @Override
    protected void onStop() {
        super.onStop();
        isSeen = false;
        tellSeen();
        clock.removeCallbacksAndMessages(null);
        lines.values().forEach(Line::close); // nothing stays open in the background
        lines.clear();
        isAsking = false;
    }

    Line line(Computer computer) {
        return lines.computeIfAbsent(computer, one -> new Line(one, computers::keep));
    }

    /** Ask what the page needs, and once in a while how the other computers are. */
    private void ask() {
        clock.removeCallbacksAndMessages(null);
        if (!isSeen) {
            return;
        }
        clock.postDelayed(this::ask, EVERY);
        Computer now = computers.now();
        if (now == null || page == null) {
            return;
        }
        long time = android.os.SystemClock.uptimeMillis();
        if (othersAt == 0 || time - othersAt > OTHERS_EVERY) {
            othersAt = time;
            for (Computer other : computers.all) {
                if (other != now) {
                    askDay(other);
                }
            }
        }
        if (isAsking) {
            return;
        }
        Page asker = page;
        try {
            JSONObject asked = asker.wanted();
            if (asked == null) {
                return;
            }
            isAsking = true;
            line(now).ask(asked.put("seen", seen), answer -> {
                isAsking = false;
                if (page != asker || computers.now() != now) {
                    return;
                }
                isHere.put(now, answer != null);
                if (answer == null) {
                    seen = null;
                    asker.lost();
                } else if (!answer.optBoolean("same")) {
                    seen = answer.optString("seen");
                    if (answer.has("chats")) {
                        keep(now, answer);
                    }
                    asker.show(answer);
                }
            });
        } catch (JSONException impossible) {
            throw new IllegalStateException(impossible);
        }
    }

    /** What a computer says of its day is for every section, the bar and the widget. */
    private void keep(Computer computer, JSONObject day) {
        days.put(computer, day);
        bar.show(day);
        Widget.show(this, computer, day);
    }

    JSONObject day(Computer computer) {
        return days.get(computer);
    }

    private void askDay(Computer computer) {
        line(computer).ask(asked("today"), answer -> {
            boolean isNew = !Boolean.valueOf(answer != null).equals(isHere.put(computer, answer != null));
            if (answer != null) {
                isNew |= !answer.optString("seen").equals(days.containsKey(computer) ? days.get(computer).optString("seen") : "");
                days.put(computer, answer);
            }
            if (isNew && page instanceof AskPage ask) {
                ask.showComputers();
            }
        });
    }

    /** What is on the screen needs no notice. */
    private void tellSeen() {
        Watch.seen = isSeen && page instanceof ChatPage chat ? chat.place() : "";
        if (!Watch.seen.isEmpty()) {
            getSystemService(android.app.NotificationManager.class).cancel(Watch.seen, 2);
        }
    }

    /** The answer comes to the phone, also if the app is closed. */
    void watch(Computer computer, String project, String session) {
        Watch.start(this, computer, project, session, true);
        if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, NOTICES);
        }
    }

    static JSONObject asked(String what) {
        return with(new JSONObject(), "do", what);
    }

    /** What to ask with something more. The names are ours, so it cannot fail. */
    static JSONObject with(JSONObject asked, String name, Object value) {
        try {
            return asked.put(name, value);
        } catch (JSONException impossible) {
            throw new IllegalStateException(impossible);
        }
    }

    /**
     * Do something on the computer, once although it is sent twice. What it has to say first is shown, and what goes wrong is told.
     * `done` gets the answer, or null when it was not done.
     */
    void act(Computer computer, JSONObject asked, Consumer<JSONObject> done) {
        if (!asked.has("number")) {
            with(asked, "number", UUID.randomUUID().toString());
        }
        line(computer).ask(asked, answer -> {
            if (isDestroyed()) {
                return;
            }
            JSONObject confirm = answer == null ? null : answer.optJSONObject("confirm");
            if (confirm != null) {
                boolean[] isSure = {false};
                new Sheet(this, confirm.optString("title")).about(confirm.optString("preview"))
                    .button(getString(R.string.go_on), true, () -> {
                        isSure[0] = true;
                        act(computer, with(with(asked, "confirmed", true), "costly", confirm.optBoolean("costly")), done);
                    }).button(getString(R.string.cancel), false, () -> {}).then(() -> root.post(() -> {
                        if (!isSure[0]) {
                            done.accept(null);
                        }
                    })).open();
                return;
            }
            if (answer == null || answer.has("error")) {
                tell(answer == null ? getString(R.string.not_done) : answer.optString("error"));
                done.accept(null);
                return;
            }
            done.accept(answer);
            hurry();
        });
    }

    void act(Computer computer, JSONObject asked) {
        act(computer, asked, answer -> {});
    }

    /** Ask again at once: something was just done. */
    void hurry() {
        seen = null;
        clock.post(this::ask);
    }

    void go(Section next) {
        section = next;
        before = this::home;
        getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_HIDDEN);
        go(switch (next) {
            case ASK -> new AskPage(this);
            case CHATS -> new ChatsPage(this);
            case TODAY -> new TodayPage(this);
            case QUOTAS -> new QuotasPage(this);
        }, false);
    }

    /** Go to a page from this one, and come back to the section where the user was. */
    void go(Page next) {
        Section from = section;
        before = () -> go(from);
        go(next, true);
    }

    /** Go to a page that goes back to another one. */
    void go(Page next, Runnable back) {
        go(next, true);
        before = back;
    }

    private void go(Page next, boolean isDeep) {
        if (page != null) {
            page.left();
        }
        if (sheet != null) {
            sheet.close();
        }
        page = next;
        seen = null;
        isAsking = false;
        frame.removeAllViews();
        View view = next.view();
        frame.addView(view);
        makeRoom();
        view.setAlpha(0);
        view.setTranslationX(isDeep ? look.dp(36) : 0);
        view.animate().alpha(1).translationX(0).setDuration(isDeep ? 220 : 160);
        bar.choose(isDeep ? null : section, computers.now() != null);
        setBack();
        tellSeen();
        hurry();
    }

    /** The bar of the hour is over the ground of the page, or over what the page puts there. */
    private void makeRoom() {
        View top = page.top();
        if (top != null) {
            top.setPadding(top.getPaddingLeft(), hourBar, top.getPaddingRight(), top.getPaddingBottom());
        }
        frame.setPadding(0, top == null ? hourBar : 0, 0, 0);
    }

    void home() {
        go(Section.ASK);
    }

    void showSheet(Sheet next) {
        if (sheet != null) {
            sheet.close();
        }
        android.view.inputmethod.InputMethodManager keyboard = getSystemService(android.view.inputmethod.InputMethodManager.class);
        keyboard.hideSoftInputFromWindow(root.getWindowToken(), 0);
        sheet = next;
        root.addView(next);
        column.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
        setBack();
    }

    void forget(Sheet old) {
        if (sheet == old) {
            sheet = null;
            column.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_AUTO);
            setBack();
        }
    }

    /** The gesture to go back closes what is over the page, then leaves the page, and leaves the app from the first one. */
    private void setBack() {
        boolean isOurs = sheet != null || !(page instanceof AskPage);
        if (isOurs == isBackOurs) {
            return;
        }
        isBackOurs = isOurs;
        if (isOurs) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, back);
        } else {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(back);
        }
    }

    private final android.window.OnBackInvokedCallback back = this::back;

    void back() {
        if (sheet != null) {
            sheet.close();
        } else {
            before.run();
        }
    }

    boolean isShowing(Page asker) {
        return page == asker && !isDestroyed();
    }

    Pictures pictures() {
        return pictures;
    }

    void pickPicture() {
        startActivityForResult(pictures.gallery(), PICTURE);
    }

    void takePicture() {
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] {Manifest.permission.CAMERA}, PHOTO);
            return;
        }
        Intent camera = pictures.camera();
        if (camera == null) {
            tell(getString(R.string.camera_failed));
            return;
        }
        try {
            startActivityForResult(camera, PHOTO);
        } catch (android.content.ActivityNotFoundException none) {
            pictures.forgetPhoto();
            tell(getString(R.string.camera_failed));
        }
    }

    @Override
    protected void onActivityResult(int asked, int result, Intent data) {
        super.onActivityResult(asked, result, data);
        Composer composer = page instanceof AskPage ask ? ask.composer() : page instanceof ChatPage chat ? chat.composer() : null;
        android.net.Uri found = asked == PHOTO ? pictures.photo() : data == null ? null : data.getData();
        if (result == RESULT_OK && composer != null && found != null) {
            composer.add(found);
        } else if (asked == PHOTO) {
            pictures.forgetPhoto();
        }
    }

    /** A sky for the whole app. */
    void chooseSky() {
        String now = Look.sky(this);
        Sheet sheet = new Sheet(this, getString(R.string.sky));
        sky(sheet, now, Look.AUTO, R.string.sky_auto, R.string.sky_auto_about);
        sky(sheet, now, Look.CYANOTYPE, R.string.sky_cyanotype, R.string.sky_cyanotype_about);
        sky(sheet, now, Look.DAYLIGHT, R.string.sky_daylight, R.string.sky_daylight_about);
        sky(sheet, now, Look.BRASS, R.string.sky_brass, R.string.sky_brass_about);
        sheet.open();
    }

    private void sky(Sheet sheet, String now, String sky, int name, int about) {
        View drawn = look.new Sign(this, now.equals(sky) ? Icon.CHECK : Icon.QUOTAS, now.equals(sky) ? look.star : look.muted, 22, 26);
        sheet.choice(drawn, getString(name), getString(about), () -> {
            Look.choose(this, sky);
            recreate();
        });
    }

    /** What is not of every day: the computers, the sky and the widget. */
    void showMore() {
        Sheet sheet = new Sheet(this, "Chorastra");
        List<Computer> all = List.copyOf(computers.all);
        for (Computer one : all) {
            boolean isNow = one == computers.now();
            sheet.choice(look.new Sign(this, isNow ? Icon.CHECK : Icon.COMPUTER, isNow ? look.star : look.ink, 22, 26), one.called, how(one), () -> {
                if (isNow) {
                    manage(one);
                } else {
                    choose(one);
                }
            });
        }
        sheet.choice(Icon.PLUS, getString(all.isEmpty() ? R.string.connect_title : R.string.connect_other), null, this::scan);
        sheet.choice(Icon.QUOTAS, getString(R.string.sky), getString(R.string.sky_about), this::chooseSky);
        if (Widget.canPin(this) && !all.isEmpty()) {
            sheet.choice(Icon.HOME, getString(R.string.widget), getString(R.string.widget_about), () -> Widget.pin(this));
        }
        sheet.open();
    }

    private String how(Computer one) {
        Boolean is = isHere.get(one);
        JSONObject day = days.get(one);
        int working = Boolean.TRUE.equals(is) && day != null ? day.optJSONArray("working").length() : 0;
        if (working > 0) {
            return getResources().getQuantityString(R.plurals.working_count, working, working);
        }
        return getString(is == null ? R.string.is_looked_for : is ? R.string.is_here : R.string.not_here);
    }

    void choose(Computer computer) {
        computers.choose(computer);
        home();
    }

    void scan() {
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            showCamera();
        } else {
            requestPermissions(new String[] {Manifest.permission.CAMERA}, CAMERA);
        }
    }

    @Override
    public void onRequestPermissionsResult(int asked, String[] names, int[] granted) {
        super.onRequestPermissionsResult(asked, names, granted);
        boolean isGiven = granted.length > 0 && granted[0] == PackageManager.PERMISSION_GRANTED;
        if (asked == CAMERA && isGiven) {
            showCamera();
        } else if (asked == PHOTO && isGiven) {
            takePicture();
        } else if (asked == CAMERA || asked == PHOTO) {
            tell(getString(R.string.camera_needed));
        }
    }

    private void showCamera() {
        LinearLayout all = Look.column(this);
        all.setPadding(look.dp(20), look.dp(18), look.dp(20), look.dp(18));
        all.addView(look.title(this, getString(R.string.connect_title), 28));
        all.addView(look.text(this, getString(R.string.connect_how), 16, look.muted), look.wide(6, 14));
        Scanner scanner = new Scanner(this, text -> connect(Line.Invite.of(text)), () -> {
            home();
            tell(getString(R.string.camera_failed));
        });
        FrameLayout hole = new FrameLayout(this);
        hole.setBackground(look.plate(look.side, 0, 18));
        hole.setClipToOutline(true);
        hole.addView(scanner);
        all.addView(hole, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        all.addView(look.pill(this, getString(R.string.cancel), false, view -> home()), look.wide(14, 0));
        go(quiet(all));
    }

    /** A page that asks nothing. */
    private static Page quiet(View view) {
        return new Page() {
            @Override
            public View view() {
                return view;
            }

            @Override
            public JSONObject wanted() {
                return null;
            }

            @Override
            public void show(JSONObject answer) {}

            @Override
            public void lost() {}
        };
    }

    private void connect(Line.Invite invite) {
        TextView said = look.text(this, getString(R.string.connecting), 17, look.muted);
        said.setGravity(Gravity.CENTER);
        go(quiet(said));
        Line.connect(invite, Build.MODEL, computer -> {
            if (isDestroyed()) {
                return;
            }
            if (computer == null) {
                home();
                tell(getString(R.string.connect_failed));
                return;
            }
            boolean isKnown = false;
            for (Computer one : computers.all) {
                isKnown |= one.name.equals(computer.name);
            }
            closeLines(computer.name);
            computers.add(computer);
            computers.use(invite);
            home();
            if (!isKnown) {
                name(computer);
            }
        });
    }

    private void closeLines(String name) {
        lines.entrySet().removeIf(one -> {
            boolean isOld = one.getKey().name.equals(name);
            if (isOld) {
                one.getValue().close();
            }
            return isOld;
        });
    }

    /** With several computers, a name that says which one it is: at home, at work, or its own. */
    private void name(Computer computer) {
        List<String> names = new ArrayList<>(List.of(getString(R.string.at_home), getString(R.string.at_work), computer.name));
        names.removeIf(name -> isTaken(name, computer));
        Sheet sheet = new Sheet(this, getString(R.string.name_title));
        for (String one : names) {
            sheet.choice((View) null, one, null, () -> rename(computer, one));
        }
        sheet.choice(Icon.PEN, getString(R.string.name_other), null,
            () -> write(getString(R.string.name_title), computer.called, name -> rename(computer, name))).open();
    }

    private boolean isTaken(String name, Computer except) {
        for (Computer one : computers.all) {
            if (one != except && one.called.equalsIgnoreCase(name)) {
                return true;
            }
        }
        return false;
    }

    /** Ask for a few words. */
    void write(String title, String now, Consumer<String> written) {
        EditText field = look.field(this);
        field.setSingleLine();
        field.setText(now);
        field.setSelectAllOnFocus(true);
        new Sheet(this, title).view(field).button(getString(R.string.save), true, () -> {
            String text = field.getText().toString().strip();
            if (!text.isEmpty()) {
                written.accept(text);
            }
        }).open();
        field.requestFocus();
        field.postDelayed(() -> getSystemService(android.view.inputmethod.InputMethodManager.class).showSoftInput(field, 0), 260);
    }

    private void rename(Computer computer, String name) {
        if (!name.isEmpty()) {
            computer.called = name.length() > 30 ? name.substring(0, 30) : name;
            computers.keep();
            if (page instanceof AskPage ask) {
                ask.showComputers();
            }
        }
    }

    /** What can be done with a computer. */
    void manage(Computer computer) {
        new Sheet(this, computer.called).choice(Icon.PEN, getString(R.string.rename), null, () -> name(computer))
            .choice(Icon.CLOSE, getString(R.string.remove), getString(R.string.remove_about),
                () -> new Sheet(this, getString(R.string.remove_title, computer.called)).about(getString(R.string.remove_about))
                    .button(getString(R.string.remove), true, () -> {
                        closeLines(computer.name);
                        days.remove(computer);
                        // Nothing that was written for it stays here.
                        drafts.forEach((place, draft) -> draft.text = place.startsWith(computer.name + "\n") ? "" : draft.text);
                        keepDrafts();
                        drafts.keySet().removeIf(place -> place.startsWith(computer.name + "\n"));
                        computers.remove(computer);
                        home();
                    }).button(getString(R.string.cancel), false, () -> {}).open())
            .open();
    }

    void tell(String what) {
        new Sheet(this, null).about(what).button(getString(R.string.understood), true, () -> {}).open();
    }

    /** Something went well, and needs no answer. */
    void say(String what) {
        Toast.makeText(this, what, Toast.LENGTH_SHORT).show();
    }
}
