package io.github.tralser.chorastra;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** A computer that this phone was connected to. Each one has its own key, and nothing of one goes to another. */
final class Computer {
    private static final int ADDRESSES_MAX = 6;

    /** What the user calls it here. */
    String called;
    /** What it calls itself. */
    final String name;
    final byte[] key;
    int port;
    /** Where it was found, the last place first. */
    final List<String> addresses;

    Computer(String name, byte[] key, int port, List<String> addresses) {
        this.called = name;
        this.name = name;
        this.key = key;
        this.port = port;
        this.addresses = new CopyOnWriteArrayList<>(addresses); // its line changes them while the screen keeps them
    }

    static Computer from(JSONObject kept) throws JSONException {
        List<String> addresses = new ArrayList<>();
        JSONArray all = kept.getJSONArray("addresses");
        for (int at = 0; at < all.length(); at++) {
            addresses.add(all.getString(at));
        }
        byte[] key = Channel.fromHex(kept.getString("key"));
        Computer computer = new Computer(kept.getString("name"), key, kept.getInt("port"), addresses);
        computer.called = kept.getString("called");
        return computer;
    }

    JSONObject kept() throws JSONException {
        StringBuilder hex = new StringBuilder();
        for (byte one : key) {
            hex.append(String.format("%02x", one));
        }
        return new JSONObject().put("called", called).put("name", name).put("key", hex.toString()).put("port", port)
            .put("addresses", new JSONArray(addresses));
    }

    /** It was found here, so it is where to look first the next time. */
    boolean found(String address) {
        if (!addresses.isEmpty() && addresses.get(0).equals(address)) {
            return false;
        }
        addresses.remove(address);
        addresses.add(0, address);
        return true;
    }

    /** The computer says where it is now, which changes when it goes to another network. */
    boolean isNow(JSONArray told) {
        boolean isNew = false;
        for (int at = 0; told != null && at < told.length(); at++) {
            String address = told.optString(at);
            if (!address.isEmpty() && !addresses.contains(address)) {
                addresses.add(Math.min(1, addresses.size()), address);
                isNew = true;
            }
        }
        while (addresses.size() > ADDRESSES_MAX) {
            addresses.remove(addresses.size() - 1);
        }
        return isNew;
    }
}
