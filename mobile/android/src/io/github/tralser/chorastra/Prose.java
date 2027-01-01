package io.github.tralser.chorastra;

import android.graphics.Typeface;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.style.BackgroundColorSpan;
import android.text.style.LeadingMarginSpan;
import android.text.style.RelativeSizeSpan;
import android.text.style.StyleSpan;
import android.text.style.TypefaceSpan;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** The answers of the models as they are meant to be seen: titles, lists, strong words and code. Links are not opened from here. */
final class Prose {
    private static final Pattern INSIDE = Pattern.compile("`([^`\n]+)`|\\*\\*(.+?)\\*\\*|\\[([^\\]\n]+)\\]\\((https?://[^)\\s]+)\\)");
    private static final Pattern ITEM = Pattern.compile("^(\\s*)([-*+]|\\d+[.)])\\s+(.*)$");

    private Prose() {}

    /** An answer, with its code and its tables apart, where a long line can be moved to the side. */
    static LinearLayout view(Main main, String said) {
        LinearLayout all = Look.column(main);
        StringBuilder part = new StringBuilder();
        boolean isCode = false;
        for (String line : said.strip().split("\n", -1)) {
            boolean isFence = line.stripLeading().startsWith("```");
            boolean isTable = !isCode && line.stripLeading().startsWith("|");
            boolean wasTable = !isCode && part.toString().stripLeading().startsWith("|");
            if (isFence || isTable != wasTable) {
                add(main, all, part, isCode || wasTable);
            }
            if (isFence) {
                isCode = !isCode;
            } else {
                part.append(line).append('\n');
            }
        }
        add(main, all, part, isCode || part.toString().stripLeading().startsWith("|"));
        return all;
    }

    private static void add(Main main, LinearLayout all, StringBuilder part, boolean isCode) {
        String said = isCode ? part.toString().stripTrailing() : part.toString().strip();
        part.setLength(0);
        if (said.isBlank()) {
            return;
        }
        Look look = main.look;
        TextView words = look.text(main, isCode ? said : of(said, look), isCode ? 13.5f : 16.5f, look.ink);
        words.setTextIsSelectable(true);
        if (!isCode) {
            all.addView(words, look.wide(0, 6));
            return;
        }
        words.setTypeface(Typeface.MONOSPACE);
        words.setPadding(look.dp(14), look.dp(11), look.dp(14), look.dp(12));
        HorizontalScrollView slide = new HorizontalScrollView(main);
        slide.setHorizontalScrollBarEnabled(false);
        slide.addView(words);
        slide.setBackground(look.plate(look.side, 0, 12));
        slide.setClipToOutline(true);
        all.addView(slide, look.wide(4, 10));
    }

    static CharSequence of(String said, Look look) {
        SpannableStringBuilder out = new SpannableStringBuilder();
        for (String line : said.split("\n", -1)) {
            int from = out.length();
            int level = 0;
            while (level < line.length() && level < 6 && line.charAt(level) == '#') {
                level++;
            }
            Matcher item = ITEM.matcher(line);
            if (level > 0 && line.startsWith(" ", level)) {
                inside(out, line.substring(level + 1), look);
                out.append('\n');
                mark(out, from, new StyleSpan(Typeface.BOLD), new RelativeSizeSpan(level < 3 ? 1.18f : 1.06f));
            } else if (item.matches()) {
                boolean isNumber = Character.isDigit(item.group(2).charAt(0));
                out.append(isNumber ? item.group(2) + " " : "•  ");
                inside(out, item.group(3), look);
                out.append('\n');
                int deep = look.dp(6 + 5 * Math.min(item.group(1).length(), 8));
                mark(out, from, new LeadingMarginSpan.Standard(deep, deep + look.dp(isNumber ? 20 : 14)));
            } else {
                inside(out, line, look);
                out.append('\n');
            }
        }
        while (out.length() > 0 && out.charAt(out.length() - 1) == '\n') {
            out.delete(out.length() - 1, out.length());
        }
        return out;
    }

    /** The words alone, for a notice. */
    static String plain(String said) {
        return said.strip().replaceAll("(?m)^\\s*```.*\n?|^#{1,6} ", "").replaceAll("\\*\\*|`", "");
    }

    private static void inside(SpannableStringBuilder out, String line, Look look) {
        Matcher found = INSIDE.matcher(line);
        int last = 0;
        while (found.find()) {
            out.append(line, last, found.start());
            int from = out.length();
            if (found.group(1) != null) {
                out.append(found.group(1));
                mark(out, from, new TypefaceSpan("monospace"), new RelativeSizeSpan(0.9f), new BackgroundColorSpan(look.side));
            } else if (found.group(2) != null) {
                inside(out, found.group(2), look);
                mark(out, from, new StyleSpan(Typeface.BOLD));
            } else {
                out.append(found.group(3)).append(" (").append(found.group(4)).append(")");
            }
            last = found.end();
        }
        out.append(line, last, line.length());
    }

    private static void mark(SpannableStringBuilder out, int from, Object... marks) {
        for (Object mark : marks) {
            out.setSpan(mark, from, out.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
    }
}
