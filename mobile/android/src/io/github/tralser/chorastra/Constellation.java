package io.github.tralser.chorastra;

import java.util.ArrayList;
import java.util.List;

/** The stars of a project. The same name always gives the same ones, here and on the computer. */
final class Constellation {
    /** Across, down and radius of each star, in a square of 24. */
    final List<float[]> stars = new ArrayList<>();
    /** Which stars are joined. */
    final List<int[]> links = new ArrayList<>();
    private int seed;

    Constellation(String name) {
        seed = seedOf(name);
        int wanted = 5 + (int) (next() * 3);
        List<double[]> places = new ArrayList<>();
        for (int tries = 0; tries < 300 && places.size() < wanted; tries++) {
            double[] star = {2.5 + next() * 19, 2.5 + next() * 19};
            if (places.stream().allMatch(other -> far(other, star) > 6)) {
                places.add(star);
            }
        }
        places.sort((one, other) -> Double.compare(one[0], other[0]));
        for (int star = 1; star < places.size(); star++) {
            int near = 0;
            for (int other = 1; other < star; other++) {
                near = far(places.get(other), places.get(star)) < far(places.get(near), places.get(star)) ? other : near;
            }
            links.add(new int[] {near, star});
        }
        int brightest = (int) (next() * places.size());
        for (int star = 0; star < places.size(); star++) {
            double size = star == brightest ? 2.5 : 1.25 + next() * 0.5;
            stars.add(new float[] {(float) places.get(star)[0], (float) places.get(star)[1], (float) size});
        }
    }

    private static int seedOf(String name) {
        return name.codePoints().reduce((int) 2_166_136_261L, (seed, letter) -> (seed ^ letter) * 16_777_619);
    }

    private static double far(double[] one, double[] other) {
        return Math.hypot(one[0] - other[0], one[1] - other[1]);
    }

    /** From 0 to 1. */
    private double next() {
        seed += 0x6d2b79f5;
        int mixed = (seed ^ seed >>> 15) * (1 | seed);
        mixed ^= mixed + (mixed ^ mixed >>> 7) * (61 | mixed);
        return Integer.toUnsignedLong(mixed ^ mixed >>> 14) / 4_294_967_296.0;
    }
}
