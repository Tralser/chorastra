package io.github.tralser.chorastra;

import java.io.DataInputStream;
import java.io.EOFException;
import java.io.IOException;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyFactory;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.PublicKey;
import java.security.spec.X509EncodedKeySpec;
import java.util.Arrays;
import javax.crypto.Cipher;
import javax.crypto.KeyAgreement;
import javax.crypto.Mac;
import javax.crypto.spec.GCMParameterSpec;
import javax.crypto.spec.SecretKeySpec;

/**
 * The closed channel with the computer. The other side, and why it is so, is in {@code native/src/channel.rs}: a key for this time
 * only (X25519) mixed with the one that both already have, and AES-256-GCM with a key for each direction.
 */
final class Channel implements AutoCloseable {
    private static final byte VERSION = 1;
    private static final int TAG = 16;
    private static final int MOST = 16 * 1024 * 1024;
    /** What goes before the 32 bytes of a public key of X25519 so that Java reads it. */
    private static final byte[] BEFORE_KEY = {0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x03, 0x21, 0x00};

    private final Socket socket;
    private final DataInputStream in;
    private final OutputStream out;
    private final Way mine;
    private final Way theirs;

    Channel(String address, int port, byte[] key, int patience) throws IOException, GeneralSecurityException {
        socket = new Socket();
        try {
            socket.setTcpNoDelay(true);
            socket.connect(new InetSocketAddress(address, port), patience);
            socket.setSoTimeout(8000);
            in = new DataInputStream(socket.getInputStream());
            out = socket.getOutputStream();
            KeyPair pair = KeyPairGenerator.getInstance("XDH").generateKeyPair();
            byte[] own = Arrays.copyOfRange(pair.getPublic().getEncoded(), BEFORE_KEY.length, BEFORE_KEY.length + 32);
            out.write(ByteBuffer.allocate(1 + 16 + 32).put(VERSION).put(name(key)).put(own).array());
            byte[] other = new byte[32];
            in.readFully(other);
            byte[] encoded = ByteBuffer.allocate(BEFORE_KEY.length + 32).put(BEFORE_KEY).put(other).array();
            PublicKey theirKey = KeyFactory.getInstance("XDH").generatePublic(new X509EncodedKeySpec(encoded));
            KeyAgreement agreement = KeyAgreement.getInstance("XDH");
            agreement.init(pair.getPrivate());
            agreement.doPhase(theirKey, true);
            byte[] shared = agreement.generateSecret();
            mine = new Way(sealed(key, text("chorastra 1 from phone"), own, other, shared));
            theirs = new Way(sealed(key, text("chorastra 1 from computer"), own, other, shared));
        } catch (IOException | GeneralSecurityException | RuntimeException error) {
            socket.close();
            throw error;
        }
    }

    /** Say something and wait for the answer. */
    byte[] ask(byte[] said, int patience) throws IOException, GeneralSecurityException {
        socket.setSoTimeout(patience);
        byte[] closed = mine.turn(Cipher.ENCRYPT_MODE, said);
        out.write(ByteBuffer.allocate(4 + closed.length).putInt(closed.length).put(closed).array());
        int size = in.readInt();
        if (size < TAG || size > MOST) {
            throw new EOFException();
        }
        byte[] heard = new byte[size];
        in.readFully(heard);
        return theirs.turn(Cipher.DECRYPT_MODE, heard);
    }

    @Override
    public void close() {
        try {
            socket.close();
        } catch (IOException ignored) {
            // It was already gone.
        }
    }

    /** The key that the short secret of the code on the screen gives. */
    static byte[] keyOf(byte[] secret) throws GeneralSecurityException {
        return sealed(secret, text("chorastra 1 secret"));
    }

    /** How the phone says which key it has, without saying it. */
    static byte[] name(byte[] key) throws GeneralSecurityException {
        return Arrays.copyOf(sealed(key, text("chorastra 1 name")), 16);
    }

    private static byte[] sealed(byte[] key, byte[]... parts) throws GeneralSecurityException {
        Mac seal = Mac.getInstance("HmacSHA256");
        seal.init(new SecretKeySpec(key, "HmacSHA256"));
        for (byte[] part : parts) {
            seal.update(part);
        }
        return seal.doFinal();
    }

    private static byte[] text(String text) {
        return text.getBytes(StandardCharsets.UTF_8);
    }

    static byte[] fromHex(String text) {
        if (text.length() % 2 != 0) {
            throw new IllegalArgumentException();
        }
        byte[] bytes = new byte[text.length() / 2];
        for (int at = 0; at < bytes.length; at++) {
            int high = Character.digit(text.charAt(2 * at), 16);
            int low = Character.digit(text.charAt(2 * at + 1), 16);
            if (high < 0 || low < 0) {
                throw new IllegalArgumentException();
            }
            bytes[at] = (byte) (high << 4 | low);
        }
        return bytes;
    }

    /** One direction. The same number is never used twice with a key, which is what the cipher needs. */
    private static final class Way {
        private final SecretKeySpec key;
        private long count;

        Way(byte[] key) {
            this.key = new SecretKeySpec(key, "AES");
        }

        byte[] turn(int mode, byte[] text) throws GeneralSecurityException {
            byte[] number = ByteBuffer.allocate(12).putInt(0).putLong(count++).array();
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(mode, key, new GCMParameterSpec(8 * TAG, number));
            return cipher.doFinal(text);
        }
    }
}
