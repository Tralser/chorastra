package io.github.tralser.chorastra;

import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;

/** The signs of the app, drawn with one line like the ones of the computer. */
enum Icon {
    ASK("M4 6.5 H20 V17 H11.5 L7 20.5 V17 H4 Z"),
    CHATS("M4 7 H20 M4 12 H20 M4 17 H13"),
    TODAY("M3 17.5 H21 M7 17.5 A5 5 0 0 1 17 17.5 M12 5 V8 M4.6 9.6 L6.6 11.4 M19.4 9.6 L17.4 11.4"),
    QUOTAS("M12 3.8 A8.2 8.2 0 1 0 12 20.2 A8.2 8.2 0 1 0 12 3.8 M12 3.8 A11 11 0 0 1 12 20.2"),
    SEARCH("M11 4 A7 7 0 1 0 11 18 A7 7 0 1 0 11 4 M20 20 L16 16"),
    PLUS("M12 5 V19 M5 12 H19"),
    DOTS("M5 12 H5.1 M12 12 H12.1 M19 12 H19.1"),
    BACK("M19 12 H5 M11 6 L5 12 L11 18"),
    DOWN("M6 9 L12 15 L18 9"),
    SEND("M12 19.5 V5 M6 11 L12 5 L18 11"),
    STOP("M7.5 7.5 H16.5 V16.5 H7.5 Z"),
    PLAY("M8 5.5 L18 12 L8 18.5 Z"),
    CLOCK("M12 3.8 A8.2 8.2 0 1 0 12 20.2 A8.2 8.2 0 1 0 12 3.8 M12 7.4 V12 L15.2 14"),
    CLOSE("M6 6 L18 18 M18 6 L6 18"),
    CHECK("M5 12.5 L10 17.5 L19.5 7"),
    COPY("M9 9 H19 V20 H9 Z M15 9 V4 H5 V15 H9"),
    SPEAK("M4 9.5 V14.5 H7.5 L12 18.5 V5.5 L7.5 9.5 Z M15.5 9 A4.5 4.5 0 0 1 15.5 15 M18 6.5 A8 8 0 0 1 18 17.5"),
    SHARE("M12 15 V4 M8 7.5 L12 3.5 L16 7.5 M5 12 V20 H19 V12"),
    PIN("M8 4 H16 M9.5 4 V10 L7 13.5 H17 L14.5 10 V4 M12 13.5 V20.5"),
    IMAGE("M4 5 H20 V19 H4 Z M4 16 L9 11 L13 15 L15.5 12.5 L20 17 M15.5 8.5 H15.6"),
    CAMERA("M4 7.5 H8 L9.5 5 H14.5 L16 7.5 H20 V18.5 H4 Z M12 9.6 A3.4 3.4 0 1 0 12 16.4 A3.4 3.4 0 1 0 12 9.6"),
    PEN("M5 19 L6 15 L16 5 L19 8 L9 18 Z"),
    ARCHIVE("M4 5 H20 V9 H4 Z M5.5 9 V19 H18.5 V9 M10 12.5 H14"),
    COMPUTER("M4 5 H20 V16 H4 Z M9 20 H15 M12 16 V20"),
    BRING("M12 4 V14 M8 10.5 L12 14.5 L16 10.5 M5 13 V20 H19 V13"),
    CHORD("M5 6 H19 M5 12 H19 M5 18 H19 M9 4.5 A1.5 1.5 0 1 0 9 7.5 A1.5 1.5 0 1 0 9 4.5 M14 10.5 A1.5 1.5 0 1 0 14 13.5 A1.5 1.5 0 1 0 14 10.5 "
        + "M10 16.5 A1.5 1.5 0 1 0 10 19.5 A1.5 1.5 0 1 0 10 16.5"),
    STEPS("M4 19 H9 V14.5 H14 V10 H19 V5.5"),
    HAND("M4 7 H10 L12 9 H20 V19 H4 Z M9 14 H15 M12.5 11.5 L15 14 L12.5 16.5"),
    PLUG("M9 4 V9 M15 4 V9 M7 9 H17 V12.5 A5 5 0 0 1 7 12.5 Z M12 17.5 V21"),
    HOME("M4 11.5 L12 4.5 L20 11.5 M6.5 9.5 V19.5 H17.5 V9.5");

    private final Path path;

    Icon(String drawn) {
        path = pathOf(drawn);
    }

    void draw(Canvas canvas, Paint paint, float across, float down, float size, int color) {
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeCap(Paint.Cap.ROUND);
        paint.setStrokeJoin(Paint.Join.ROUND);
        paint.setStrokeWidth(this == DOTS ? 3.2f : 1.7f);
        paint.setColor(color);
        canvas.save();
        canvas.translate(across - size / 2, down - size / 2);
        canvas.scale(size / 24, size / 24);
        canvas.drawPath(path, paint);
        canvas.restore();
    }

    /** Only what the signs use: M, L, H, V, Z and the round arcs. */
    private static Path pathOf(String drawn) {
        Path path = new Path();
        String[] words = drawn.trim().split("\\s+");
        float[] at = new float[7];
        float across = 0;
        float down = 0;
        for (int word = 0; word < words.length;) {
            char kind = words[word].charAt(0);
            int count = switch (kind) {
                case 'M', 'L' -> 2;
                case 'A' -> 7;
                case 'H', 'V' -> 1;
                default -> 0;
            };
            for (int one = 0; one < count; one++) {
                at[one] = Float.parseFloat(one == 0 ? words[word].substring(1) : words[word + one]);
            }
            word += Math.max(1, count);
            float fromAcross = across;
            float fromDown = down;
            switch (kind) {
                case 'H' -> across = at[0];
                case 'V' -> down = at[0];
                case 'M', 'L', 'A' -> {
                    across = at[count - 2];
                    down = at[count - 1];
                }
                default -> path.close();
            }
            if (kind == 'M') {
                path.moveTo(across, down);
            } else if (kind == 'A') {
                arc(path, fromAcross, fromDown, across, down, at[0], at[4] != 0);
            } else if (kind != 'Z') {
                path.lineTo(across, down);
            }
        }
        return path;
    }

    /** The short arc of a circle between two places, or half of it. */
    private static void arc(Path path, float x1, float y1, float x2, float y2, float radius, boolean isClockwise) {
        float half = (float) Math.hypot(x2 - x1, y2 - y1) / 2;
        float away = (float) Math.sqrt(Math.max(0, radius * radius - half * half)) * (isClockwise ? 1 : -1);
        float x = (x1 + x2) / 2 - (y2 - y1) / (2 * half) * away;
        float y = (y1 + y2) / 2 + (x2 - x1) / (2 * half) * away;
        double from = Math.toDegrees(Math.atan2(y1 - y, x1 - x));
        double sweep = Math.toDegrees(Math.atan2(y2 - y, x2 - x)) - from;
        sweep = isClockwise ? (sweep + 360) % 360 : -((360 - sweep) % 360);
        path.arcTo(x - radius, y - radius, x + radius, y + radius, (float) from, (float) sweep, false);
    }
}
