package io.github.tralser.chorastra;

import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * Reads the code that the computer shows, from what the camera sees. It only knows what Chorastra draws: QR codes up to version 10
 * with the correction level M. So the app needs nothing from anybody else.
 */
final class CodeReader {
    /** For each version: how many words correct each block, and the number and size of the blocks. */
    private static final int[][] BLOCKS = {
        {}, {10, 1, 16}, {16, 1, 28}, {26, 1, 44}, {18, 2, 32}, {24, 2, 43}, {16, 4, 27}, {18, 4, 31}, {22, 2, 38, 2, 39},
        {22, 3, 36, 2, 37}, {26, 4, 43, 1, 44},
    };
    private static final int[][] ALIGNED = {
        {}, {}, {6, 18}, {6, 22}, {6, 26}, {6, 30}, {6, 34}, {6, 22, 38}, {6, 24, 42}, {6, 26, 46}, {6, 28, 50},
    };
    private static final String LETTERS = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";
    private static final int[] POWERS = new int[512];
    private static final int[] LOGS = new int[256];

    static {
        int value = 1;
        for (int at = 0; at < 255; at++) {
            POWERS[at] = POWERS[at + 255] = value;
            LOGS[value] = at;
            value = value << 1 ^ (value >= 128 ? 0x11d : 0);
        }
    }

    private final int width;
    private final int height;
    private final boolean[] dark;

    private CodeReader(byte[] light, int stride, int width, int height) {
        this.width = width;
        this.height = height;
        this.dark = darkOnes(light, stride, width, height);
    }

    /** What the code of an image says, or null. The image is the light of each point, line after line. */
    static String read(byte[] light, int stride, int width, int height) {
        CodeReader reader = new CodeReader(light, stride, width, height);
        List<double[]> corners = reader.corners();
        int count = Math.min(corners.size(), 8);
        for (int a = 0; a < count; a++) {
            for (int b = a + 1; b < count; b++) {
                for (int c = b + 1; c < count; c++) {
                    String text = reader.readFrom(corners.get(a), corners.get(b), corners.get(c));
                    if (text != null) {
                        return text;
                    }
                }
            }
        }
        return null;
    }

    /** A point is dark if it is darker than what is around it, so that a shadow over the screen does not matter. */
    private static boolean[] darkOnes(byte[] light, int stride, int width, int height) {
        long[] sums = new long[(width + 1) * (height + 1)];
        for (int y = 0; y < height; y++) {
            long line = 0;
            for (int x = 0; x < width; x++) {
                line += light[y * stride + x] & 0xff;
                sums[(y + 1) * (width + 1) + x + 1] = sums[y * (width + 1) + x + 1] + line;
            }
        }
        int around = Math.max(12, Math.min(width, height) / 14);
        boolean[] dark = new boolean[width * height];
        for (int y = 0; y < height; y++) {
            int top = Math.max(0, y - around);
            int bottom = Math.min(height, y + around + 1);
            for (int x = 0; x < width; x++) {
                int left = Math.max(0, x - around);
                int right = Math.min(width, x + around + 1);
                long sum = sums[bottom * (width + 1) + right] - sums[top * (width + 1) + right] - sums[bottom * (width + 1) + left]
                    + sums[top * (width + 1) + left];
                long size = (long) (bottom - top) * (right - left);
                dark[y * width + x] = (light[y * stride + x] & 0xff) * size * 100 < sum * 92;
            }
        }
        return dark;
    }

    private boolean at(double x, double y) {
        int column = (int) Math.floor(x);
        int line = (int) Math.floor(y);
        return column >= 0 && line >= 0 && column < width && line < height && dark[line * width + column];
    }

    /** The big squares of the corners: x, y, the size of a module and how many lines saw each one. The clearest go first. */
    private List<double[]> corners() {
        List<double[]> found = new ArrayList<>();
        int[] runs = new int[5];
        for (int y = 0; y < height; y += 2) {
            Arrays.fill(runs, 0);
            boolean last = false;
            for (int x = 0; x <= width; x++) {
                boolean now = x < width && dark[y * width + x];
                if (x == 0 || now == last) {
                    runs[4]++;
                } else {
                    if (last && isCorner(runs)) {
                        look(found, x - runs[4] - runs[3] - runs[2] / 2.0, y + 0.5, sum(runs));
                    }
                    System.arraycopy(runs, 1, runs, 0, 4);
                    runs[4] = 1;
                }
                last = now;
            }
        }
        found.sort((one, other) -> Double.compare(other[3], one[3]));
        return found;
    }

    private void look(List<double[]> found, double x, double y, int size) {
        double[] down = middle(x, y, 0, 1, size);
        double[] across = down == null ? null : middle(x, down[0], 1, 0, size);
        if (across == null || middle(across[0], down[0], 0.7071, 0.7071, size) == null) {
            return;
        }
        double module = (down[1] + across[1]) / 14;
        for (double[] one : found) {
            if (Math.hypot(one[0] - across[0], one[1] - down[0]) < 3 * module && Math.abs(one[2] - module) < Math.max(1, one[2] / 2)) {
                double seen = one[3];
                one[0] = (one[0] * seen + across[0]) / (seen + 1);
                one[1] = (one[1] * seen + down[0]) / (seen + 1);
                one[2] = (one[2] * seen + module) / (seen + 1);
                one[3]++;
                return;
            }
        }
        found.add(new double[] {across[0], down[0], module, 1});
    }

    /** From a point in the middle of a corner, its center along a line and how long the corner is there. */
    private double[] middle(double x, double y, double right, double down, int size) {
        int[] runs = new int[5];
        // How far the middle square and the whole corner go, to each side.
        double[][] ends = new double[2][2];
        for (int side = 0; side < 2; side++) {
            int way = side == 0 ? -1 : 1;
            int step = side;
            for (int part = 2; part >= 0 && part < 5; part += way) {
                while (at(x + way * step * right, y + way * step * down) == (part % 2 == 0) && step <= 2 * size) {
                    runs[part]++;
                    step++;
                }
                ends[side][part == 2 ? 0 : 1] = step - 0.5;
            }
        }
        if (!isCorner(runs) || sum(runs) > 2 * size) {
            return null;
        }
        double shift = (ends[1][0] - ends[0][0] + ends[1][1] - ends[0][1]) / 4;
        return new double[] {(down > 0 ? y : x) + shift * Math.max(right, down), sum(runs)};
    }

    private static int sum(int[] runs) {
        return runs[0] + runs[1] + runs[2] + runs[3] + runs[4];
    }

    /** Dark, light, three times dark, light and dark. */
    private static boolean isCorner(int[] runs) {
        int all = sum(runs);
        if (all < 7 || runs[0] == 0 || runs[1] == 0 || runs[2] == 0 || runs[3] == 0 || runs[4] == 0) {
            return false;
        }
        double module = all / 7.0;
        double most = module * 0.6 + 0.5;
        return Math.abs(runs[0] - module) < most && Math.abs(runs[1] - module) < most && Math.abs(runs[2] - 3 * module) < 3 * most
            && Math.abs(runs[3] - module) < most && Math.abs(runs[4] - module) < most;
    }

    private String readFrom(double[] one, double[] two, double[] three) {
        double[] sizes = {one[2], two[2], three[2]};
        Arrays.sort(sizes);
        if (sizes[2] > 1.8 * sizes[0]) {
            return null;
        }
        // The corner of the top left is in front of the longest side.
        double[] first = one;
        double[] right = two;
        double[] down = three;
        double a = between(two, three);
        double b = between(one, three);
        double c = between(one, two);
        if (b >= a && b >= c) {
            first = two;
            right = one;
        } else if (c >= a && c >= b) {
            first = three;
            down = one;
        }
        if ((right[0] - first[0]) * (down[1] - first[1]) - (right[1] - first[1]) * (down[0] - first[0]) < 0) {
            double[] other = right;
            right = down;
            down = other;
        }
        double long1 = between(first, right);
        double long2 = between(first, down);
        if (Math.max(long1, long2) > 2.2 * Math.min(long1, long2)) {
            return null;
        }
        // A square that is turned is longer across, so its size is taken along the sides of the code.
        double across = (along(first, right) + along(right, first)) / 2;
        double along = (along(first, down) + along(down, first)) / 2;
        int guess = (int) Math.round(((long1 / across + long2 / along) / 2 + 7 - 17) / 4);
        for (int off : new int[] {0, 1, -1, 2, -2}) {
            int version = guess + off;
            if (version < 1 || version >= BLOCKS.length) {
                continue;
            }
            String text = readAs(version, first, right, down);
            if (text != null) {
                return text;
            }
        }
        return null;
    }

    /** The size of a module in a corner, towards another. */
    private double along(double[] from, double[] to) {
        double far = between(from, to);
        double x = (to[0] - from[0]) / far;
        double y = (to[1] - from[1]) / far;
        double end = 0;
        for (int way = -1; way <= 1; way += 2) {
            double step = 0;
            for (int part = 0; part < 3; part++) {
                while (at(from[0] + way * step * x, from[1] + way * step * y) == (part % 2 == 0) && step < 8 * from[2]) {
                    step += 0.25;
                }
            }
            end += step;
        }
        return Math.max(1, end / 7);
    }

    private static double between(double[] one, double[] other) {
        return Math.hypot(one[0] - other[0], one[1] - other[1]);
    }

    private String readAs(int version, double[] first, double[] right, double[] down) {
        int size = 17 + 4 * version;
        double far = size - 3.5;
        // Where the fourth corner would be if the screen was seen from the front.
        double[] fourth = {right[0] + down[0] - first[0], right[1] + down[1] - first[1]};
        List<double[]> tries = new ArrayList<>();
        if (version > 1) {
            double part = (size - 10.0) / (size - 7.0);
            double x = first[0] + part * (fourth[0] - first[0]);
            double y = first[1] + part * (fourth[1] - first[1]);
            double sides = size - 7;
            double[] across = {(right[0] - first[0]) / sides, (right[1] - first[1]) / sides};
            double[] along = {(down[0] - first[0]) / sides, (down[1] - first[1]) / sides};
            for (double[] mark : marks(x, y, across, along)) {
                tries.add(mapping(first, right, down, mark, 3.5, far, size - 6.5));
            }
        }
        tries.add(mapping(first, right, down, fourth, 3.5, far, far));
        for (double[] map : tries) {
            String text = map == null ? null : readWith(map, version, size);
            if (text != null) {
                return text;
            }
        }
        return null;
    }

    /** The small squares near a place, the nearest first. */
    private List<double[]> marks(double x, double y, double[] across, double[] along) {
        double module = (Math.hypot(across[0], across[1]) + Math.hypot(along[0], along[1])) / 2;
        List<double[]> found = new ArrayList<>();
        double reach = 7 * module;
        double step = Math.max(1, module / 3);
        for (double down = -reach; down <= reach; down += step) {
            for (double right = -reach; right <= reach; right += step) {
                double score = markAt(x + right, y + down, across, along);
                if (score >= 23) {
                    found.add(new double[] {x + right, y + down, score * 100 - Math.hypot(right, down) / module});
                }
            }
        }
        found.sort((one, other) -> Double.compare(other[2], one[2]));
        List<double[]> out = new ArrayList<>();
        for (double[] one : found) {
            boolean isNew = true;
            for (double[] other : out) {
                isNew &= between(one, other) > module;
            }
            if (isNew && out.size() < 4) {
                out.add(centered(one, found, module));
            }
        }
        return out;
    }

    /** The middle of the places that see the same mark as well. */
    private static double[] centered(double[] one, List<double[]> found, double module) {
        double x = 0;
        double y = 0;
        int count = 0;
        for (double[] other : found) {
            if (between(one, other) <= module && Math.round(other[2] / 100) == Math.round(one[2] / 100)) {
                x += other[0];
                y += other[1];
                count++;
            }
        }
        return new double[] {x / count, y / count};
    }

    private double markAt(double x, double y, double[] across, double[] along) {
        int score = 0;
        for (int down = -2; down <= 2; down++) {
            for (int right = -2; right <= 2; right++) {
                boolean isDark = Math.max(Math.abs(down), Math.abs(right)) != 1;
                double px = x + right * across[0] + down * along[0];
                double py = y + right * across[1] + down * along[1];
                score += at(px, py) == isDark ? 1 : 0;
            }
        }
        return score;
    }

    /** The perspective that takes the modules to the points of the image: eight numbers, from four places that are known. */
    private static double[] mapping(double[] first, double[] right, double[] down, double[] fourth, double near, double far, double last) {
        double[][] rows = new double[8][];
        double[][] from = {{near, near}, {far, near}, {near, far}, {last, last}};
        double[][] to = {first, right, down, fourth};
        for (int at = 0; at < 4; at++) {
            double u = from[at][0];
            double v = from[at][1];
            double x = to[at][0];
            double y = to[at][1];
            rows[2 * at] = new double[] {u, v, 1, 0, 0, 0, -u * x, -v * x, x};
            rows[2 * at + 1] = new double[] {0, 0, 0, u, v, 1, -u * y, -v * y, y};
        }
        for (int column = 0; column < 8; column++) {
            int best = column;
            for (int row = column + 1; row < 8; row++) {
                best = Math.abs(rows[row][column]) > Math.abs(rows[best][column]) ? row : best;
            }
            if (Math.abs(rows[best][column]) < 1e-9) {
                return null;
            }
            double[] other = rows[column];
            rows[column] = rows[best];
            rows[best] = other;
            for (int row = 0; row < 8; row++) {
                if (row != column) {
                    double times = rows[row][column] / rows[column][column];
                    for (int at = column; at < 9; at++) {
                        rows[row][at] -= times * rows[column][at];
                    }
                }
            }
        }
        double[] map = new double[8];
        for (int at = 0; at < 8; at++) {
            map[at] = rows[at][8] / rows[at][at];
        }
        return map;
    }

    private String readWith(double[] map, int version, int size) {
        boolean[][] modules = new boolean[size][size];
        for (int row = 0; row < size; row++) {
            for (int column = 0; column < size; column++) {
                double u = column + 0.5;
                double v = row + 0.5;
                double under = map[6] * u + map[7] * v + 1;
                modules[row][column] = at((map[0] * u + map[1] * v + map[2]) / under, (map[3] * u + map[4] * v + map[5]) / under);
            }
        }
        return decode(modules, version);
    }

    /** What the modules of a code say, or null. */
    static String decode(boolean[][] modules, int version) {
        int mask = mask(modules);
        if (mask < 0) {
            return null;
        }
        byte[] data = corrected(words(modules, version, mask), version);
        return data == null ? null : text(data, version);
    }

    /** Which of the eight masks it has. It is written twice, and with some wrong points it is still known. */
    private static int mask(boolean[][] modules) {
        int size = modules.length;
        int[] places = {0, 1, 2, 3, 4, 5, 7, 8};
        int one = 0;
        int other = 0;
        for (int at = 0; at < 8; at++) {
            one |= modules[places[at]][8] ? 1 << at : 0;
            other |= modules[8][size - 1 - at] ? 1 << at : 0;
        }
        for (int at = 8; at < 15; at++) {
            one |= modules[8][at == 8 ? 7 : 14 - at] ? 1 << at : 0;
            other |= modules[size - 15 + at][8] ? 1 << at : 0;
        }
        int best = 4;
        int found = -1;
        for (int mask = 0; mask < 8; mask++) {
            int rest = mask << 10; // the level M is 00
            for (int bit = 14; bit >= 10; bit--) {
                rest ^= (rest >> bit & 1) * (0x537 << (bit - 10));
            }
            int whole = (mask << 10 | rest) ^ 0x5412;
            int wrong = Math.min(Integer.bitCount(whole ^ one), Integer.bitCount(whole ^ other));
            if (wrong < best) {
                best = wrong;
                found = mask;
            }
        }
        return found;
    }

    private static boolean isMasked(int mask, int row, int column) {
        return switch (mask) {
            case 0 -> (row + column) % 2 == 0;
            case 1 -> row % 2 == 0;
            case 2 -> column % 3 == 0;
            case 3 -> (row + column) % 3 == 0;
            case 4 -> (row / 2 + column / 3) % 2 == 0;
            case 5 -> row * column % 2 + row * column % 3 == 0;
            case 6 -> (row * column % 2 + row * column % 3) % 2 == 0;
            default -> ((row + column) % 2 + row * column % 3) % 2 == 0;
        };
    }

    /** The points that say nothing of the text: corners, lines, small squares and what tells the format. */
    private static boolean isFixed(int version, int size, int row, int column) {
        if (row == 6 || column == 6 || row < 9 && column < 9 || row < 9 && column >= size - 8 || row >= size - 8 && column < 9) {
            return true;
        }
        if (version >= 7 && (row < 6 && column >= size - 11 || column < 6 && row >= size - 11)) {
            return true;
        }
        int[] places = ALIGNED[version];
        for (int down : places) {
            for (int right : places) {
                boolean isCorner = down == 6 && right == 6 || down == 6 && right == size - 7 || down == size - 7 && right == 6;
                if (!isCorner && Math.abs(row - down) <= 2 && Math.abs(column - right) <= 2) {
                    return true;
                }
            }
        }
        return false;
    }

    private static int[] words(boolean[][] modules, int version, int mask) {
        int size = modules.length;
        int[] shape = BLOCKS[version];
        int count = 0;
        for (int at = 1; at < shape.length; at += 2) {
            count += shape[at] * (shape[at + 1] + shape[0]);
        }
        int[] words = new int[count];
        int bit = 0;
        boolean isUp = true;
        for (int right = size - 1; right > 0; right -= 2) {
            if (right == 6) {
                right--;
            }
            for (int step = 0; step < size; step++) {
                int row = isUp ? size - 1 - step : step;
                for (int column = right; column > right - 2; column--) {
                    if (!isFixed(version, size, row, column) && bit < 8 * count) {
                        boolean isOn = modules[row][column] != isMasked(mask, row, column);
                        words[bit / 8] |= isOn ? 128 >> bit % 8 : 0;
                        bit++;
                    }
                }
            }
            isUp = !isUp;
        }
        return words;
    }

    /** Put each block together, correct it and join what they say. */
    private static byte[] corrected(int[] words, int version) {
        int[] shape = BLOCKS[version];
        List<int[]> blocks = new ArrayList<>();
        int longest = 0;
        for (int at = 1; at < shape.length; at += 2) {
            for (int one = 0; one < shape[at]; one++) {
                blocks.add(new int[shape[at + 1] + shape[0]]);
                longest = Math.max(longest, shape[at + 1]);
            }
        }
        int next = 0;
        for (int at = 0; at < longest; at++) {
            for (int[] block : blocks) {
                if (at < block.length - shape[0]) {
                    block[at] = words[next++];
                }
            }
        }
        for (int at = 0; at < shape[0]; at++) {
            for (int[] block : blocks) {
                block[block.length - shape[0] + at] = words[next++];
            }
        }
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (int[] block : blocks) {
            if (!correct(block, shape[0])) {
                return null;
            }
            for (int at = 0; at < block.length - shape[0]; at++) {
                out.write(block[at]);
            }
        }
        return out.toByteArray();
    }

    private static int times(int one, int other) {
        return one == 0 || other == 0 ? 0 : POWERS[LOGS[one] + LOGS[other]];
    }

    private static int inverse(int one) {
        return POWERS[255 - LOGS[one]];
    }

    /** Reed and Solomon's correction, with the method of Berlekamp and Massey to find where the wrong words are. */
    private static boolean correct(int[] block, int extra) {
        int[] signs = signs(block, extra);
        if (signs == null) {
            return true;
        }
        int[] where = new int[extra + 1];
        int[] before = new int[extra + 1];
        where[0] = before[0] = 1;
        int wrong = 0;
        int gap = 1;
        int last = 1;
        for (int at = 0; at < extra; at++) {
            int off = signs[at];
            for (int back = 1; back <= wrong; back++) {
                off ^= times(where[back], signs[at - back]);
            }
            if (off == 0) {
                gap++;
                continue;
            }
            int[] kept = where.clone();
            int scale = times(off, inverse(last));
            for (int to = gap; to <= extra; to++) {
                where[to] ^= times(scale, before[to - gap]);
            }
            if (2 * wrong <= at) {
                wrong = at + 1 - wrong;
                before = kept;
                last = off;
                gap = 1;
            } else {
                gap++;
            }
        }
        if (2 * wrong > extra) {
            return false;
        }
        int[] value = new int[extra];
        for (int at = 0; at < extra; at++) {
            for (int back = 0; back <= Math.min(at, wrong); back++) {
                value[at] ^= times(where[back], signs[at - back]);
            }
        }
        for (int at = 0; at < block.length; at++) {
            int power = block.length - 1 - at;
            int x = POWERS[(255 - power) % 255];
            if (worth(where, x) != 0) {
                continue;
            }
            int slope = 0;
            for (int odd = 1; odd <= wrong; odd += 2) {
                slope ^= times(where[odd], POWERS[LOGS[x] * (odd - 1) % 255]);
            }
            if (slope == 0) {
                return false;
            }
            block[at] ^= times(times(worth(value, x), inverse(slope)), POWERS[power % 255]);
        }
        return signs(block, extra) == null;
    }

    /** What a block has that it should not, or null if it is right. */
    private static int[] signs(int[] block, int extra) {
        int[] signs = new int[extra];
        boolean isRight = true;
        for (int at = 0; at < extra; at++) {
            for (int word : block) {
                signs[at] = times(signs[at], POWERS[at]) ^ word;
            }
            isRight &= signs[at] == 0;
        }
        return isRight ? null : signs;
    }

    private static int worth(int[] parts, int x) {
        int sum = 0;
        for (int at = parts.length - 1; at >= 0; at--) {
            sum = times(sum, x) ^ parts[at];
        }
        return sum;
    }

    private static String text(byte[] data, int version) {
        Bits bits = new Bits(data);
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        boolean isBig = version > 9;
        while (bits.left() >= 4) {
            int kind = bits.take(4);
            if (kind == 0) {
                break;
            }
            int size = switch (kind) {
                case 1 -> isBig ? 12 : 10;
                case 2 -> isBig ? 11 : 9;
                case 4 -> isBig ? 16 : 8;
                default -> 0;
            };
            if (size == 0 || bits.left() < size) {
                return null;
            }
            int count = bits.take(size);
            while (count > 0) {
                int step = kind == 4 ? 1 : Math.min(count, kind == 1 ? 3 : 2);
                int length = kind == 4 ? 8 : kind == 1 ? 3 * step + 1 : step == 2 ? 11 : 6;
                if (bits.left() < length) {
                    return null;
                }
                int value = bits.take(length);
                String said = kind == 1 ? String.format("%0" + step + "d", value) : null;
                if (kind == 2) {
                    if (value >= (step == 2 ? 45 * 45 : 45)) {
                        return null;
                    }
                    said = step == 2 ? "" + LETTERS.charAt(value / 45) + LETTERS.charAt(value % 45) : "" + LETTERS.charAt(value);
                }
                if (said == null) {
                    out.write(value);
                } else {
                    out.writeBytes(said.getBytes(StandardCharsets.US_ASCII));
                }
                count -= step;
            }
        }
        return new String(out.toByteArray(), StandardCharsets.UTF_8);
    }

    private static final class Bits {
        private final byte[] data;
        private int at;

        Bits(byte[] data) {
            this.data = data;
        }

        int left() {
            return 8 * data.length - at;
        }

        int take(int count) {
            int value = 0;
            for (int taken = 0; taken < count; taken++, at++) {
                value = value << 1 | data[at / 8] >> 7 - at % 8 & 1;
            }
            return value;
        }
    }
}
