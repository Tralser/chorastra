package io.github.tralser.chorastra;

import java.awt.Color;
import java.awt.Graphics2D;
import java.awt.image.BufferedImage;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.List;
import java.util.Locale;
import java.util.Random;

/** What the app does without a phone: the codes are read as a hand holds the phone, and the keys are the ones of the computer. */
final class AppTest {
    private AppTest() {}

    public static void main(String[] args) throws Exception {
        // The same values are in the tests of `native/src/channel.rs`.
        byte[] key = Channel.keyOf(Channel.fromHex("07".repeat(16)));
        check(Arrays.equals(key, Channel.fromHex("5a3094e63d3a2cb1adeb2aa8c7c7ad82430349736287abb0d4b4d024feda3a57")), "a key");
        check(Arrays.equals(Channel.name(key), Channel.fromHex("ed9e87a0a528776a3761d8b098262f99")), "the name of a key");
        // The same stars are in the tests of `native/src/look.rs`.
        check(stars("coro").equals("5.76 21.42 1.35, 6.74 6.96 1.62, 9.76 13.15 2.50, 14.72 17.24 1.51, 15.20 4.57 1.67, 20.08 20.60 1.25, "
            + "20.96 10.61 1.70 [0-1, 1-2, 2-3, 1-4, 3-5, 4-6]"), "the stars of a project: " + stars("coro"));
        check(stars("a\u00f1o \ud83d\ude00").equals("3.78 11.52 1.30, 5.77 3.78 1.31, 9.82 13.21 1.35, 12.11 5.36 1.66, 20.04 19.79 2.50 "
            + "[0-1, 0-2, 1-3, 2-4]"), "the stars of another");
        List<String> lines = Files.readAllLines(Path.of(args[0]), StandardCharsets.UTF_8);
        int codes = 0;
        int seen = 0;
        int tries = 0;
        for (int at = 0; at < lines.size(); codes++) {
            String said = lines.get(at++);
            int size = lines.get(at).length();
            boolean[][] modules = new boolean[size][size];
            for (int row = 0; row < size; row++, at++) {
                for (int column = 0; column < size; column++) {
                    modules[row][column] = lines.get(at).charAt(column) == '#';
                }
            }
            check(said.equals(CodeReader.decode(modules, (size - 17) / 4)), "a clean code: " + said);
            Random random = new Random(codes);
            for (int one = 0; one < 25; one++, tries++) {
                byte[] light = photo(modules, random, 960, 720);
                String read = CodeReader.read(light, 960, 960, 720);
                check(read == null || read.equals(said), "it never says something else");
                seen += read != null ? 1 : 0;
            }
            // Some wrong words are corrected, and too many are not taken for good.
            for (int row = 12; row < 15; row++) {
                for (int column = 12; column < 16; column++) {
                    modules[row][column] ^= true;
                }
            }
            check(said.equals(CodeReader.decode(modules, (size - 17) / 4)), "a stain");
            for (int row = 9; row < size - 9; row++) {
                for (int column = 9; column < size - 9; column++) {
                    modules[row][column] ^= random.nextBoolean();
                }
            }
            check(CodeReader.decode(modules, (size - 17) / 4) == null, "noise");
        }
        byte[] noise = new byte[960 * 720];
        new Random(7).nextBytes(noise);
        check(CodeReader.read(noise, 960, 960, 720) == null, "an image without a code");
        System.out.println(codes + " codes, " + seen + " of " + tries + " photos read");
        check(codes > 0 && seen >= tries * 0.9, "most photos are read, and the camera takes many");
    }

    private static String stars(String name) {
        Constellation found = new Constellation(name);
        List<String> stars = found.stars.stream().map(star -> String.format(Locale.ROOT, "%.2f %.2f %.2f", star[0], star[1], star[2])).toList();
        return String.join(", ", stars) + " " + found.links.stream().map(link -> link[0] + "-" + link[1]).toList();
    }

    private static void check(boolean isRight, String what) {
        if (!isRight) {
            throw new AssertionError(what);
        }
    }

    /** Turned, from one side, far, with noise, blur and a shadow. */
    private static byte[] photo(boolean[][] modules, Random random, int width, int height) {
        int size = modules.length;
        int each = 8;
        BufferedImage code = new BufferedImage((size + 8) * each, (size + 8) * each, BufferedImage.TYPE_BYTE_GRAY);
        Graphics2D pen = code.createGraphics();
        pen.setColor(Color.WHITE);
        pen.fillRect(0, 0, code.getWidth(), code.getHeight());
        pen.setColor(Color.BLACK);
        for (int row = 0; row < size; row++) {
            for (int column = 0; column < size; column++) {
                if (modules[row][column]) {
                    pen.fillRect((column + 4) * each, (row + 4) * each, each, each);
                }
            }
        }
        double turn = random.nextDouble() * 2 * Math.PI;
        double tiltX = (random.nextDouble() - 0.5) * 0.9;
        double tiltY = (random.nextDouble() - 0.5) * 0.9;
        double scale = (0.45 + 0.4 * random.nextDouble()) * height / code.getWidth();
        double shiftX = width / 2.0 + (random.nextDouble() - 0.5) * 120;
        double shiftY = height / 2.0 + (random.nextDouble() - 0.5) * 60;
        double half = code.getWidth() / 2.0;
        double[] sharp = new double[width * height];
        for (int y = 0; y < height; y++) {
            for (int x = 0; x < width; x++) {
                // From the photo back to the screen, which leans away from the phone.
                double px = (x - shiftX) / scale;
                double py = (y - shiftY) / scale;
                double under = 1 - (px * Math.sin(tiltX) + py * Math.sin(tiltY)) / (4 * half);
                double u = px / under / Math.cos(tiltX);
                double v = py / under / Math.cos(tiltY);
                int column = (int) Math.floor(u * Math.cos(turn) + v * Math.sin(turn) + half);
                int row = (int) Math.floor(-u * Math.sin(turn) + v * Math.cos(turn) + half);
                boolean isIn = column >= 0 && row >= 0 && column < code.getWidth() && row < code.getHeight();
                double light = isIn ? code.getRaster().getSample(column, row, 0) * 0.75 + 25 : 40;
                sharp[y * width + x] = light * (0.6 + 0.4 * x / width);
            }
        }
        byte[] out = new byte[width * height];
        for (int y = 1; y < height - 1; y++) {
            for (int x = 1; x < width - 1; x++) {
                double sum = 0;
                for (int near = 0; near < 9; near++) {
                    sum += sharp[(y + near / 3 - 1) * width + x + near % 3 - 1];
                }
                out[y * width + x] = (byte) Math.max(0, Math.min(255, sum / 9 + random.nextGaussian() * 8));
            }
        }
        return out;
    }
}
