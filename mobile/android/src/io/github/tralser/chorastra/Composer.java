package io.github.tralser.chorastra;

import android.graphics.Bitmap;
import android.net.Uri;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.Gravity;
import android.view.View;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONObject;

/** Where a message is written, whom it is for, and in which way it is asked. */
final class Composer {
    /** The ways of asking, as the computer calls them. Empty is a question to one. */
    static final String COUNCIL = "council";
    static final String PLAN = "plan";
    static final String AGENT = "agent";

    /** Where the message goes. */
    interface Place {
        String project();

        /** Empty for a new chat. */
        String session();

        void sent(String project, String session, String text);
    }

    /** A picture that the computer already has. */
    private record Picture(String id, Bitmap small) {}

    /** What is being written. */
    static final class Draft {
        String text = "";
        /** The question goes before what another app shared. */
        boolean isAtStart;
        private String mode = "";
        /** Nobody chosen is Chorastra's own choice. */
        private final Set<String> to = new LinkedHashSet<>();
        private boolean isDeal;
        /** The programs of the computer that the answer can use. */
        private final Set<String> programs = new LinkedHashSet<>();
        private final List<Picture> pictures = new ArrayList<>();
    }

    private static final int LETTERS_MAX = 20_000;
    private static final int PICTURES_MAX = 4;
    private static final int VOICES_MAX = 3;

    final LinearLayout view;
    private final Main main;
    private final Look look;
    private final Computer computer;
    private final Place place;
    private final Draft draft;
    private final TextView notice;
    private final LinearLayout options;
    private final LinearLayout pictures;
    private final EditText field;
    private final FrameLayout send;
    private String known = "";
    private String working;
    private boolean isSending;
    private int reading;

    Composer(Main main, Computer computer, Place place, Draft draft) {
        this.main = main;
        this.look = main.look;
        this.computer = computer;
        this.place = place;
        this.draft = draft;
        view = Look.column(main);
        view.setBackgroundColor(look.side);
        view.setPadding(look.dp(12), look.dp(8), look.dp(12), look.dp(8));
        notice = look.text(main, "", 14, look.bad);
        notice.setVisibility(View.GONE);
        notice.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        view.addView(notice, look.wide(0, 6));
        options = Look.row(main);
        view.addView(slide(options), look.wide(0, 8));
        pictures = Look.row(main);
        view.addView(slide(pictures), look.wide(0, 0));
        LinearLayout row = Look.row(main);
        row.setGravity(Gravity.BOTTOM);
        row.addView(look.sign(main, Icon.PLUS, look.ink, main.getString(R.string.add), view -> more()));
        field = look.field(main);
        field.setHint(R.string.ask_hint);
        field.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        field.setMaxLines(6);
        field.setFilters(new android.text.InputFilter[] {new android.text.InputFilter.LengthFilter(LETTERS_MAX)});
        field.setBackground(look.plate(look.surface, look.line(), 22));
        field.setText(draft.text);
        field.setSelection(draft.isAtStart ? 0 : field.length());
        draft.isAtStart = false;
        field.addTextChangedListener(new TextWatcher() {
            @Override
            public void beforeTextChanged(CharSequence text, int start, int count, int after) {}

            @Override
            public void onTextChanged(CharSequence text, int start, int before, int count) {}

            @Override
            public void afterTextChanged(Editable text) {
                draft.text = text.toString();
                showSend();
            }
        });
        row.addView(field, look.place(0, 1, 2, 0, 8, 0));
        send = new FrameLayout(main);
        Look.press(send, view -> press());
        row.addView(send, new LinearLayout.LayoutParams(look.dp(46), look.dp(46)));
        view.addView(row);
        showOptions();
        showPictures();
        showSend();
    }

    private HorizontalScrollView slide(View inside) {
        HorizontalScrollView slide = new HorizontalScrollView(main);
        slide.setHorizontalScrollBarEnabled(false);
        slide.addView(inside);
        return slide;
    }

    private List<JSONObject> voices() {
        return DayPage.list(main.day(computer), "voices");
    }

    /** Whether somebody can do what is asked now. */
    private boolean can(JSONObject voice) {
        return voice.optBoolean("can") && (!draft.mode.equals(AGENT) || voice.optBoolean("agent"));
    }

    /** The programs that this message can take. Two agents would get in the way of each other there. */
    private List<JSONObject> programs() {
        JSONObject day = main.day(computer);
        JSONObject all = day == null ? null : day.optJSONObject("programs");
        boolean isDuel = draft.mode.equals(AGENT) && draft.to.size() > 1;
        return all == null || isDuel || draft.mode.equals(PLAN) ? List.of() : DayPage.list(all, place.project());
    }

    private int most() {
        return draft.mode.isEmpty() || draft.mode.equals(PLAN) ? 1 : VOICES_MAX;
    }

    /** Who can answer now, which changes with what is left of each plan. */
    void showOptions() {
        List<JSONObject> can = new ArrayList<>(voices());
        can.removeIf(voice -> !can(voice));
        if (main.day(computer) != null) {
            draft.to.removeIf(name -> can.stream().noneMatch(voice -> voice.optString("name").equals(name)));
        }
        List<JSONObject> programs = programs();
        StringBuilder print = new StringBuilder(draft.mode + draft.to + draft.isDeal + draft.programs + programs);
        can.forEach(voice -> print.append('|').append(voice.optString("name")));
        if (options.getChildCount() > 0 && known.contentEquals(print)) {
            return;
        }
        known = print.toString();
        options.removeAllViews();
        if (!draft.mode.isEmpty()) {
            int name = draft.mode.equals(COUNCIL) ? R.string.way_council : draft.mode.equals(PLAN) ? R.string.way_plan : R.string.way_agent;
            leaving(main.getString(name), main.getString(name), view -> begin(""));
        }
        for (JSONObject program : programs) {
            if (draft.programs.contains(program.optString("name"))) {
                leaving(level(program), program.optString("label"), view -> take(program));
            }
        }
        if (!draft.mode.equals(COUNCIL)) {
            options.addView(look.chip(main, main.getString(R.string.auto), draft.to.isEmpty(), view -> {
                draft.to.clear();
                showOptions();
            }), look.small(6));
        }
        for (JSONObject voice : can) {
            String name = voice.optString("name");
            options.addView(look.chip(main, voice.optString("shown"), draft.to.contains(name), view -> choose(name)), look.small(6));
        }
        if (draft.mode.equals(AGENT) && draft.to.size() < 2) {
            TextView deal = look.chip(main, main.getString(R.string.deal), draft.isDeal, view -> {
                draft.isDeal ^= true;
                showOptions();
            });
            options.addView(deal, look.small(6));
        }
        tell(!can.isEmpty() || main.day(computer) == null ? null : main.getString(R.string.nobody, computer.called));
    }

    /** What the message has of its own, which goes away when it is pressed. */
    private void leaving(String said, String name, View.OnClickListener leave) {
        TextView chip = look.chip(main, said + "  ×", false, leave);
        chip.setTextColor(look.star);
        chip.setContentDescription(main.getString(R.string.leave_way, name));
        chip.setBackground(look.plate(0, look.star, 22));
        options.addView(chip, look.small(10));
    }

    private String level(JSONObject program) {
        return main.getString(program.optBoolean("changes") ? R.string.program_changes : R.string.program_looks, program.optString("label"));
    }

    /** Take a program with the message, or leave it. */
    private void take(JSONObject program) {
        String name = program.optString("name");
        if (!draft.programs.remove(name)) {
            draft.programs.add(name);
        }
        showOptions();
    }

    private void choose(String name) {
        if (most() == 1) {
            draft.to.clear();
            draft.to.add(name);
        } else if (!draft.to.remove(name) && draft.to.size() < VOICES_MAX) {
            draft.to.add(name);
        }
        showOptions();
    }

    /** Ask in another way, with the ones that can do it. What is written stays. */
    void begin(String mode) {
        if (mode.equals(AGENT) && !hasFolder()) {
            main.tell(main.getString(R.string.agent_needs_folder, place.project()));
            return;
        }
        draft.mode = draft.mode.equals(mode) ? "" : mode;
        draft.to.clear();
        draft.isDeal = false;
        if (draft.mode.equals(COUNCIL)) {
            voices().stream().filter(this::can).limit(2).forEach(voice -> draft.to.add(voice.optString("name")));
        }
        showOptions();
        if (!mode.isEmpty()) {
            field.requestFocus();
            main.getSystemService(android.view.inputmethod.InputMethodManager.class).showSoftInput(field, 0);
        }
    }

    private boolean hasFolder() {
        JSONObject day = main.day(computer);
        JSONObject folders = day == null ? null : day.optJSONObject("folders");
        return folders != null && folders.has(place.project());
    }

    /** What can go with the message, and the other ways of asking. */
    private void more() {
        Sheet sheet = new Sheet(main, null);
        if (draft.mode.isEmpty() || draft.mode.equals(COUNCIL)) {
            sheet.choice(Icon.IMAGE, main.getString(R.string.picture), null, main::pickPicture);
            sheet.choice(Icon.CAMERA, main.getString(R.string.photo), main.getString(R.string.photo_about), main::takePicture);
        }
        for (JSONObject program : programs()) {
            if (!draft.programs.contains(program.optString("name"))) {
                sheet.choice(Icon.PLUG, level(program), main.getString(R.string.program_about), () -> take(program));
            }
        }
        sheet.choice(Icon.CHORD, main.getString(R.string.way_council), main.getString(R.string.way_council_about), () -> begin(COUNCIL));
        sheet.choice(Icon.STEPS, main.getString(R.string.way_plan), main.getString(R.string.way_plan_about), () -> begin(PLAN));
        String folder = hasFolder() ? main.day(computer).optJSONObject("folders").optString(place.project()) : "";
        sheet.choice(Icon.HAND, main.getString(R.string.way_agent),
            folder.isEmpty() ? main.getString(R.string.way_agent_no_folder) : main.getString(R.string.way_agent_about, folder), () -> begin(AGENT));
        sheet.choice(Icon.CLOCK, main.getString(R.string.send_later), main.getString(R.string.send_later_about), this::later);
        sheet.open();
    }

    private void later() {
        if (draft.text.isBlank()) {
            main.tell(main.getString(R.string.write_first));
            return;
        }
        Sheet sheet = new Sheet(main, main.getString(R.string.send_later));
        for (JSONObject when : DayPage.list(main.day(computer), "whens")) {
            sheet.choice(Icon.CLOCK, when.optString("label"), when.optString("hint"), () -> ask(when.optJSONObject("when")));
        }
        sheet.open();
    }

    /** A picture that was chosen, taken, or shared from another app. */
    void add(Uri from) {
        if (draft.pictures.size() + reading >= PICTURES_MAX) {
            main.tell(main.getString(R.string.too_many_pictures, PICTURES_MAX));
            return;
        }
        reading++;
        showSend();
        main.pictures().read(from, ready -> {
            if (ready == null) {
                reading--;
                showSend();
                main.tell(main.getString(R.string.not_a_picture));
                return;
            }
            main.act(computer, Main.with(Main.asked("picture"), "content", ready.content()), answer -> {
                reading--;
                if (answer != null) {
                    draft.pictures.add(new Picture(answer.optString("picture"), ready.small()));
                    showPictures();
                }
                showSend();
            });
        });
    }

    private void showPictures() {
        pictures.removeAllViews();
        for (Picture one : draft.pictures) {
            ImageView small = new ImageView(main);
            small.setImageBitmap(one.small);
            small.setScaleType(ImageView.ScaleType.CENTER_CROP);
            small.setBackground(look.plate(look.surface, 0, 12));
            small.setClipToOutline(true);
            small.setContentDescription(main.getString(R.string.remove_picture));
            Look.press(small, view -> {
                draft.pictures.remove(one);
                showPictures();
            });
            LinearLayout.LayoutParams room = new LinearLayout.LayoutParams(look.dp(58), look.dp(58));
            room.setMargins(look.dp(4), 0, look.dp(4), look.dp(8));
            pictures.addView(small, room);
        }
    }

    /** The turn that is being answered, which the button stops, or null. */
    void setWorking(String turn) {
        working = turn;
        showSend();
    }

    boolean isWorking() {
        return working != null;
    }

    void tell(String what) {
        notice.setText(what);
        notice.setVisibility(what == null ? View.GONE : View.VISIBLE);
    }

    private void showSend() {
        boolean isStop = working != null;
        boolean isReady = isStop || !draft.text.isBlank() && !isSending && reading == 0;
        send.removeAllViews();
        send.addView(look.new Sign(main, isStop ? Icon.STOP : Icon.SEND, look.onAccent, 24, 46));
        send.setBackground(look.plate(isReady ? look.accent : Look.faint(look.accent, 0.35f), 0, 23));
        send.setContentDescription(main.getString(isStop ? R.string.stop : R.string.send));
        send.setEnabled(isReady);
    }

    private void press() {
        if (working == null) {
            ask(null);
            return;
        }
        JSONObject stop = Main.with(Main.with(Main.asked("stop"), "project", place.project()), "session", place.session());
        main.act(computer, Main.with(stop, "turn", working));
    }

    /** `when` is null for now. */
    private void ask(JSONObject when) {
        if (draft.mode.equals(COUNCIL) && draft.to.size() < 2) {
            tell(main.getString(R.string.council_two));
            return;
        }
        String project = place.project();
        String text = draft.text.strip();
        JSONArray ids = new JSONArray();
        draft.pictures.forEach(one -> ids.put(one.id));
        JSONObject asked = Main.with(Main.with(Main.with(Main.asked("ask"), "project", project), "session", place.session()), "text", text);
        Main.with(asked, "to", new JSONArray(draft.to));
        Main.with(asked, "pictures", ids);
        Main.with(asked, "mode", draft.mode.equals(AGENT) && draft.to.size() > 1 ? "duel" : draft.mode);
        Main.with(asked, "deal", draft.isDeal && draft.to.size() < 2);
        JSONArray programs = new JSONArray();
        programs().stream().map(one -> one.optString("name")).filter(draft.programs::contains).forEach(programs::put);
        Main.with(asked, "programs", programs);
        if (when != null) {
            Main.with(asked, "when", when);
        }
        isSending = true;
        showSend();
        tell(null);
        main.act(computer, asked, answer -> {
            isSending = false;
            if (answer != null) {
                field.setText("");
                draft.pictures.clear();
                draft.mode = "";
                draft.isDeal = false;
                if (draft.to.size() > 1) {
                    draft.to.clear();
                }
                showPictures();
                showOptions();
            }
            showSend();
            if (answer != null && when != null) {
                main.say(main.getString(R.string.saved_for_later));
                main.go(Main.Section.TODAY);
            } else if (answer != null) {
                main.watch(computer, project, answer.optString("session"));
                place.sent(project, answer.optString("session"), text);
            }
        });
    }
}
