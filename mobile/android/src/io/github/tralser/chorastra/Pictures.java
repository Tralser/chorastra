package io.github.tralser.chorastra;

import android.content.ContentValues;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.ImageDecoder;
import android.net.Uri;
import android.provider.MediaStore;
import android.util.Base64;
import android.util.Size;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.function.Consumer;

/** The pictures that go with a question. They are made smaller here, and only the computer of the user gets them. */
final class Pictures {
    private static final int SIDE_MAX = 1600;
    private static final int THUMB = 200;
    private static final int QUALITY = 85;

    /** A picture ready to be sent, and how it looks in small. */
    record Ready(Bitmap small, String content) {}

    private final Main main;
    /** Where the camera leaves the photo, until it is read. */
    private Uri photo;

    Pictures(Main main) {
        this.main = main;
    }

    /** The user chooses, and the app sees nothing else. */
    Intent gallery() {
        return new Intent(MediaStore.ACTION_PICK_IMAGES).setType("image/*");
    }

    /** Null when there is no place for the photo. */
    Intent camera() {
        forgetPhoto();
        ContentValues about = new ContentValues();
        about.put(MediaStore.Images.Media.DISPLAY_NAME, "chorastra.jpg");
        about.put(MediaStore.Images.Media.MIME_TYPE, "image/jpeg");
        try {
            photo = main.getContentResolver().insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, about);
        } catch (RuntimeException full) {
            photo = null;
        }
        return photo == null ? null : new Intent(MediaStore.ACTION_IMAGE_CAPTURE).putExtra(MediaStore.EXTRA_OUTPUT, photo)
            .addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION | Intent.FLAG_GRANT_READ_URI_PERMISSION);
    }

    Uri photo() {
        return photo;
    }

    /** The photo was only for the question, so it does not stay in the gallery. */
    void forgetPhoto() {
        if (photo != null) {
            main.getContentResolver().delete(photo, null, null);
            photo = null;
        }
    }

    /** A picture that came from the computer, no longer than `side`, or null. */
    static Bitmap open(String content, int side) {
        try {
            ByteBuffer raw = ByteBuffer.wrap(Base64.decode(content, Base64.NO_WRAP));
            return ImageDecoder.decodeBitmap(ImageDecoder.createSource(raw), (decoder, info, source) -> {
                Size size = info.getSize();
                double part = Math.min(1, (double) side / Math.max(size.getWidth(), size.getHeight()));
                decoder.setTargetSize(Math.max(1, (int) (size.getWidth() * part)), Math.max(1, (int) (size.getHeight() * part)));
            });
        } catch (IOException | RuntimeException notOne) {
            return null;
        }
    }

    /** `done` gets null when it is not a picture. */
    void read(Uri from, Consumer<Ready> done) {
        new Thread(() -> {
            Ready ready = null;
            try {
                Bitmap whole = ImageDecoder.decodeBitmap(ImageDecoder.createSource(main.getContentResolver(), from), (decoder, info, source) -> {
                    Size size = info.getSize();
                    double part = Math.min(1, SIDE_MAX / (double) Math.max(size.getWidth(), size.getHeight()));
                    decoder.setTargetSize(Math.max(1, (int) (size.getWidth() * part)), Math.max(1, (int) (size.getHeight() * part)));
                    decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
                });
                ByteArrayOutputStream out = new ByteArrayOutputStream();
                whole.compress(Bitmap.CompressFormat.JPEG, QUALITY, out);
                double part = THUMB / (double) Math.max(whole.getWidth(), whole.getHeight());
                int width = Math.max(1, (int) (whole.getWidth() * part));
                int height = Math.max(1, (int) (whole.getHeight() * part));
                Bitmap small = Bitmap.createScaledBitmap(whole, width, height, true);
                ready = new Ready(small, Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP));
            } catch (IOException | RuntimeException notOne) {
                // Whatever it is, it cannot go with a question.
            }
            Ready found = ready;
            main.runOnUiThread(() -> {
                if (from.equals(photo)) {
                    forgetPhoto();
                }
                done.accept(found);
            });
        }).start();
    }
}
