package io.github.tralser.chorastra;

import android.app.AlertDialog;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.EditText;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.util.List;
import java.util.UUID;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Where a message is written, and whom it is for. */
final class Composer {
    /** Where the message goes. */
    interface Place {
        String project();

        /** Empty for a new chat. */
        String session();

        void sent(String project, String session, String text);
    }

    private static final int LETTERS_MAX = 20_000;

    final LinearLayout view;
    /** What goes before the voices, for the page that needs it. */
    final LinearLayout options;
    private final Main main;
    private final Look look;
    private final Computer computer;
    private final Place place;
    private final TextView notice;
    private final EditText field;
    private final TextView send;
    /** Nobody chosen is Chorastra's own choice. */
    private String to = "";
    private String known = "";
    private String working;
    /** The same number when a message is sent again, so that the computer asks it once. */
    private String number;
    private boolean isSending;

    Composer(Main main, Computer computer, Place place) {
        this.main = main;
        this.look = main.look;
        this.computer = computer;
        this.place = place;
        view = Look.column(main);
        view.setBackgroundColor(look.side);
        view.setPadding(look.dp(14), look.dp(8), look.dp(14), look.dp(10));
        notice = look.text(main, "", 14, look.bad);
        notice.setVisibility(View.GONE);
        notice.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        view.addView(notice, look.wide(0, 6));
        options = Look.row(main);
        HorizontalScrollView slide = new HorizontalScrollView(main);
        slide.setHorizontalScrollBarEnabled(false);
        slide.addView(options);
        view.addView(slide, look.wide(0, 8));
        LinearLayout row = Look.row(main);
        row.setGravity(Gravity.BOTTOM);
        field = new EditText(main);
        field.setHint(R.string.ask_hint);
        field.setHintTextColor(look.muted);
        field.setTextColor(look.ink);
        field.setTextSize(17);
        field.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        field.setMaxLines(6);
        field.setFilters(new android.text.InputFilter[] {new android.text.InputFilter.LengthFilter(LETTERS_MAX)});
        field.setBackground(look.plate(look.surface, look.line(), 20));
        field.setPadding(look.dp(16), look.dp(11), look.dp(16), look.dp(11));
        row.addView(field, look.place(0, 1, 0, 0, 10, 0));
        send = look.pill(main, main.getString(R.string.send), true, view -> press());
        row.addView(send);
        view.addView(row);
        showVoices();
    }

    /** Who can answer now, which changes with what is left of each plan. */
    void showVoices() {
        JSONObject day = main.days.get(computer);
        JSONArray all = day == null ? new JSONArray() : day.optJSONArray("voices");
        StringBuilder print = new StringBuilder(to);
        for (int at = 0; at < all.length(); at++) {
            print.append('|').append(all.optJSONObject(at).optBoolean("can") ? all.optJSONObject(at).optString("name") : "");
        }
        if (options.getChildCount() > 0 && known.contentEquals(print)) {
            return;
        }
        known = print.toString();
        options.removeViews(0, options.getChildCount());
        voice("", main.getString(R.string.auto));
        boolean isSomeone = day == null;
        for (int at = 0; at < all.length(); at++) {
            JSONObject one = all.optJSONObject(at);
            if (one.optBoolean("can")) {
                voice(one.optString("name"), one.optString("shown"));
                isSomeone = true;
            }
        }
        tell(isSomeone ? null : main.getString(R.string.nobody, computer.called));
    }

    private void voice(String name, String shown) {
        boolean isChosen = name.equals(to);
        TextView pill = look.pill(main, shown, isChosen, view -> {
            to = name;
            showVoices();
        });
        pill.setTextSize(14);
        pill.setMinHeight(look.dp(38));
        pill.setPadding(look.dp(14), look.dp(5), look.dp(14), look.dp(5));
        pill.setSelected(isChosen);
        options.addView(pill, look.small(6));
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
        send.setText(main.getString(working != null ? R.string.stop : R.string.send));
        send.setEnabled(!isSending);
        send.setAlpha(isSending ? 0.5f : 1);
    }

    private void press() {
        try {
            if (working != null) {
                JSONObject stop = Main.asked("stop").put("project", place.project()).put("session", place.session()).put("turn", working);
                main.line(computer).ask(stop, answer -> main.hurry());
                return;
            }
        } catch (JSONException impossible) {
            throw new IllegalStateException(impossible);
        }
        String text = field.getText().toString().strip();
        if (!text.isEmpty()) {
            number = UUID.randomUUID().toString();
            ask(place.project(), text, false);
        }
    }

    private void ask(String project, String text, boolean isConfirmed) {
        isSending = true;
        showSend();
        tell(null);
        JSONObject asked = Main.asked("ask");
        try {
            asked.put("project", project).put("session", place.session()).put("text", text).put("number", number)
                .put("confirmed", isConfirmed).put("to", new JSONArray(to.isEmpty() ? List.of() : List.of(to)));
        } catch (JSONException impossible) {
            throw new IllegalStateException(impossible);
        }
        main.line(computer).ask(asked, answer -> {
            isSending = false;
            showSend();
            if (main.isDestroyed()) {
                return;
            }
            JSONObject confirm = answer == null ? null : answer.optJSONObject("confirm");
            if (answer == null) {
                tell(main.getString(R.string.not_sent));
            } else if (answer.has("error")) {
                tell(answer.optString("error"));
            } else if (confirm != null) {
                new AlertDialog.Builder(main).setTitle(confirm.optString("title")).setMessage(confirm.optString("preview"))
                    .setPositiveButton(R.string.send, (dialog, which) -> ask(project, text, true)).setNegativeButton(R.string.cancel, null).show();
            } else {
                field.setText("");
                main.watch(computer, project, answer.optString("session"));
                place.sent(project, answer.optString("session"), text);
            }
        });
    }
}
