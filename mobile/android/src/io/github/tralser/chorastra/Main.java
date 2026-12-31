package io.github.tralser.chorastra;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Insets;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.window.OnBackInvokedDispatcher;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** The only window of the app: the page of a computer, a chat of it, or the camera to connect another. */
public final class Main extends Activity {
    /** What a page needs to know of its computer, again and again while it is seen. */
    interface Page {
        View view();

        JSONObject wanted() throws JSONException;

        void show(JSONObject answer);

        /** The computer could not be found. */
        void lost();
    }

    private static final int CAMERA = 1;
    private static final int NOTICES = 2;
    private static final long EVERY = 1400;
    private static final long OTHERS_EVERY = 12_000;

    Look look;
    Computers computers;
    /** What each computer said last of how it is, to see it at once when it is chosen. */
    final Map<Computer, JSONObject> days = new HashMap<>();
    final Map<Computer, Boolean> isHere = new HashMap<>();
    /** Where the user wants to ask, in each computer. */
    final Map<Computer, String> projects = new HashMap<>();
    private final Map<Computer, Line> lines = new HashMap<>();
    private final Handler clock = new Handler(Looper.getMainLooper());
    private FrameLayout frame;
    private Page page;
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
        frame = new FrameLayout(this);
        frame.setBackgroundColor(look.ground);
        frame.setOnApplyWindowInsetsListener((view, insets) -> {
            Insets bars = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.ime() | WindowInsets.Type.displayCutout());
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom);
            return WindowInsets.CONSUMED;
        });
        fillWindow();
        setContentView(frame);
        int bright = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
        getWindow().getInsetsController().setSystemBarsAppearance(look.isLight ? bright : 0, bright);
        home();
        if (state == null) {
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

    /** A notice was pressed, or another app read a code. The code could be of anybody, so the user has to say yes. */
    private void open(Intent intent) {
        if (intent.hasExtra("session")) {
            Watch.open(intent, this);
            return;
        }
        Line.Invite invite = Intent.ACTION_VIEW.equals(intent.getAction()) ? Line.Invite.of(intent.getDataString()) : null;
        if (invite != null) {
            new AlertDialog.Builder(this).setTitle(R.string.connect_title)
                .setMessage(getString(R.string.connect_sure, String.join(", ", invite.addresses)))
                .setPositiveButton(R.string.connect, (dialog, which) -> connect(invite)).setNegativeButton(R.string.cancel, null).show();
        }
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
                    asker.show(answer);
                }
            });
        } catch (JSONException impossible) {
            throw new IllegalStateException(impossible);
        }
    }

    private void askDay(Computer computer) {
        line(computer).ask(asked("today"), answer -> {
            boolean isNew = !Boolean.valueOf(answer != null).equals(isHere.put(computer, answer != null));
            if (answer != null) {
                isNew |= !answer.optString("seen").equals(days.containsKey(computer) ? days.get(computer).optString("seen") : "");
                days.put(computer, answer);
            }
            if (isNew && page instanceof HomePage home) {
                home.showComputers();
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
        try {
            return new JSONObject().put("do", what);
        } catch (JSONException impossible) {
            throw new IllegalStateException(impossible);
        }
    }

    /** Ask again at once: something was just done. */
    void hurry() {
        seen = null;
        clock.post(this::ask);
    }

    void go(Page next) {
        page = next;
        seen = null;
        isAsking = false;
        frame.removeAllViews();
        frame.addView(next.view());
        setBack(!(next instanceof HomePage));
        tellSeen();
        hurry();
    }

    void home() {
        getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_HIDDEN);
        go(new HomePage(this));
    }

    /** The gesture to go back leaves a page, and leaves the app from the first one. */
    private void setBack(boolean isOurs) {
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

    private final android.window.OnBackInvokedCallback back = this::home;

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
        if (asked == CAMERA && granted.length > 0 && granted[0] == PackageManager.PERMISSION_GRANTED) {
            showCamera();
        } else if (asked == CAMERA) {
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
        String[] shown = names.toArray(new String[0]);
        new AlertDialog.Builder(this).setTitle(R.string.name_title).setItems(shown, (dialog, at) -> rename(computer, shown[at]))
            .setNeutralButton(R.string.name_other, (dialog, which) -> write(computer)).show();
    }

    private boolean isTaken(String name, Computer except) {
        for (Computer one : computers.all) {
            if (one != except && one.called.equalsIgnoreCase(name)) {
                return true;
            }
        }
        return false;
    }

    private void write(Computer computer) {
        EditText field = new EditText(this);
        field.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        field.setText(computer.called);
        field.setSelectAllOnFocus(true);
        FrameLayout around = new FrameLayout(this);
        around.setPadding(look.dp(22), look.dp(6), look.dp(22), 0);
        around.addView(field);
        new AlertDialog.Builder(this).setTitle(R.string.name_title).setView(around)
            .setPositiveButton(R.string.save, (dialog, which) -> rename(computer, field.getText().toString().strip()))
            .setNegativeButton(R.string.cancel, null).show();
    }

    private void rename(Computer computer, String name) {
        if (!name.isEmpty()) {
            computer.called = name.length() > 30 ? name.substring(0, 30) : name;
            computers.keep();
            if (page instanceof HomePage home) {
                home.showComputers();
            }
        }
    }

    /** What can be done with a computer. */
    void manage(Computer computer) {
        String[] choices = {getString(R.string.rename), getString(R.string.remove)};
        new AlertDialog.Builder(this).setTitle(computer.called).setItems(choices, (dialog, at) -> {
            if (at == 0) {
                name(computer);
                return;
            }
            new AlertDialog.Builder(this).setTitle(getString(R.string.remove_title, computer.called)).setMessage(R.string.remove_about)
                .setPositiveButton(R.string.remove, (sure, which) -> {
                    closeLines(computer.name);
                    days.remove(computer);
                    computers.remove(computer);
                    home();
                }).setNegativeButton(R.string.cancel, null).show();
        }).show();
    }

    void tell(String what) {
        new AlertDialog.Builder(this).setMessage(what).setPositiveButton(R.string.understood, null).show();
    }
}
