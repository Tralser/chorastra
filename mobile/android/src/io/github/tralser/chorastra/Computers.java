package io.github.tralser.chorastra;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;
import org.json.JSONArray;
import org.json.JSONException;

/** The computers of this phone. They are kept closed with a key that never leaves the phone. */
final class Computers {
    private static final String OWN_KEY = "computers";
    private static final int NUMBER = 12;

    final List<Computer> all = new ArrayList<>();
    private final SharedPreferences place;
    private int now;

    Computers(Context context) {
        place = context.getSharedPreferences("chorastra", Context.MODE_PRIVATE);
        try {
            String closed = place.getString("all", null);
            if (closed != null) {
                byte[] bytes = Base64.decode(closed, Base64.NO_WRAP);
                Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                cipher.init(Cipher.DECRYPT_MODE, ownKey(), new GCMParameterSpec(128, bytes, 0, NUMBER));
                JSONArray kept = new JSONArray(new String(cipher.doFinal(bytes, NUMBER, bytes.length - NUMBER), StandardCharsets.UTF_8));
                for (int at = 0; at < kept.length(); at++) {
                    all.add(Computer.from(kept.getJSONObject(at)));
                }
            }
        } catch (GeneralSecurityException | java.io.IOException | JSONException | RuntimeException lost) {
            all.clear(); // they have to be connected again
        }
        now = Math.max(0, Math.min(place.getInt("now", 0), all.size() - 1));
    }

    /** The one that is seen, or null if there is none yet. */
    Computer now() {
        return all.isEmpty() ? null : all.get(now);
    }

    void choose(Computer computer) {
        now = Math.max(0, all.indexOf(computer));
        place.edit().putInt("now", now).apply();
    }

    /** One that was already here and is connected again takes its own place. */
    void add(Computer computer) {
        int old = -1;
        for (int at = 0; at < all.size(); at++) {
            old = all.get(at).name.equals(computer.name) ? at : old;
        }
        if (old >= 0) {
            computer.called = all.get(old).called;
            all.set(old, computer);
        } else {
            all.add(computer);
        }
        keep();
        choose(computer);
    }

    /** A code connects once, and Android can bring the last one again. Its secret is not kept, only its print. */
    void use(Line.Invite invite) {
        place.edit().putInt("used", Arrays.hashCode(invite.secret)).apply();
    }

    boolean isUsed(Line.Invite invite) {
        return place.contains("used") && place.getInt("used", 0) == Arrays.hashCode(invite.secret);
    }

    void remove(Computer computer) {
        Computer shown = now();
        all.remove(computer);
        keep();
        choose(shown == computer ? null : shown);
    }

    void keep() {
        try {
            JSONArray kept = new JSONArray();
            for (Computer one : all) {
                kept.put(one.kept());
            }
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, ownKey());
            byte[] closed = cipher.doFinal(kept.toString().getBytes(StandardCharsets.UTF_8));
            byte[] whole = new byte[NUMBER + closed.length];
            System.arraycopy(cipher.getIV(), 0, whole, 0, NUMBER);
            System.arraycopy(closed, 0, whole, NUMBER, closed.length);
            place.edit().putString("all", Base64.encodeToString(whole, Base64.NO_WRAP)).apply();
        } catch (GeneralSecurityException | java.io.IOException | JSONException error) {
            throw new IllegalStateException(error);
        }
    }

    private static SecretKey ownKey() throws GeneralSecurityException, java.io.IOException {
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        if (store.getKey(OWN_KEY, null) instanceof SecretKey known) {
            return known;
        }
        KeyGenerator maker = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        maker.init(new KeyGenParameterSpec.Builder(OWN_KEY, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).setKeySize(256)
            .build());
        return maker.generateKey();
    }
}
