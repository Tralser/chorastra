package io.github.tralser.chorastra;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.ImageFormat;
import android.graphics.Matrix;
import android.graphics.SurfaceTexture;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.params.OutputConfiguration;
import android.hardware.camera2.params.SessionConfiguration;
import android.media.Image;
import android.media.ImageReader;
import android.os.Handler;
import android.os.HandlerThread;
import android.util.Size;
import android.view.Surface;
import android.view.TextureView;
import java.nio.ByteBuffer;
import java.util.List;
import java.util.function.Consumer;

/** What the camera sees, until there is a code in it. The images are read here and are never kept. */
final class Scanner extends TextureView implements TextureView.SurfaceTextureListener {
    private final Consumer<String> found;
    private final Runnable failed;
    private HandlerThread thread;
    private Handler worker;
    private CameraDevice camera;
    private ImageReader reader;
    private boolean isDone;

    Scanner(Context context, Consumer<String> found, Runnable failed) {
        super(context);
        this.found = found;
        this.failed = failed;
        setSurfaceTextureListener(this);
    }

    @Override
    public void onSurfaceTextureAvailable(SurfaceTexture texture, int width, int height) {
        thread = new HandlerThread("camera");
        thread.start();
        worker = new Handler(thread.getLooper());
        try {
            start(texture);
        } catch (CameraAccessException | RuntimeException error) {
            failed.run();
        }
    }

    @SuppressLint("MissingPermission") // the screen asks for it before it makes this
    private void start(SurfaceTexture texture) throws CameraAccessException {
        CameraManager manager = getContext().getSystemService(CameraManager.class);
        String back = null;
        for (String id : manager.getCameraIdList()) {
            Integer facing = manager.getCameraCharacteristics(id).get(CameraCharacteristics.LENS_FACING);
            if (back == null || facing != null && facing == CameraCharacteristics.LENS_FACING_BACK) {
                back = id;
                if (facing != null && facing == CameraCharacteristics.LENS_FACING_BACK) {
                    break;
                }
            }
        }
        Size size = new Size(1280, 720);
        var sizes = manager.getCameraCharacteristics(back).get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
        for (Size one : sizes.getOutputSizes(ImageFormat.YUV_420_888)) {
            if (one.getWidth() == 1280 && one.getHeight() == 960) {
                size = one;
            }
        }
        texture.setDefaultBufferSize(size.getWidth(), size.getHeight());
        fit(size);
        reader = ImageReader.newInstance(size.getWidth(), size.getHeight(), ImageFormat.YUV_420_888, 2);
        reader.setOnImageAvailableListener(this::look, worker);
        Surface shown = new Surface(texture);
        manager.openCamera(back, new CameraDevice.StateCallback() {
            @Override
            public void onOpened(CameraDevice device) {
                camera = device;
                try {
                    see(device, shown);
                } catch (CameraAccessException | RuntimeException error) {
                    post(failed);
                }
            }

            @Override
            public void onDisconnected(CameraDevice device) {
                device.close();
            }

            @Override
            public void onError(CameraDevice device, int error) {
                device.close();
                post(failed);
            }
        }, worker);
    }

    private void see(CameraDevice device, Surface shown) throws CameraAccessException {
        CaptureRequest.Builder request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW);
        request.addTarget(shown);
        request.addTarget(reader.getSurface());
        request.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE);
        List<OutputConfiguration> outputs = List.of(new OutputConfiguration(shown), new OutputConfiguration(reader.getSurface()));
        device.createCaptureSession(new SessionConfiguration(SessionConfiguration.SESSION_REGULAR, outputs, worker::post,
            new CameraCaptureSession.StateCallback() {
                @Override
                public void onConfigured(CameraCaptureSession session) {
                    try {
                        session.setRepeatingRequest(request.build(), null, worker);
                    } catch (CameraAccessException | IllegalStateException gone) {
                        // The screen was closed meanwhile.
                    }
                }

                @Override
                public void onConfigureFailed(CameraCaptureSession session) {
                    post(failed);
                }
            }));
    }

    private void look(ImageReader from) {
        try (Image image = from.acquireLatestImage()) {
            if (image == null || isDone) {
                return;
            }
            Image.Plane plane = image.getPlanes()[0];
            ByteBuffer buffer = plane.getBuffer();
            byte[] light = new byte[Math.max(buffer.remaining(), plane.getRowStride() * image.getHeight())];
            buffer.get(light, 0, buffer.remaining());
            String text = CodeReader.read(light, plane.getRowStride(), image.getWidth(), image.getHeight());
            if (Line.Invite.of(text) != null) {
                isDone = true;
                post(() -> found.accept(text));
            }
        } catch (IllegalStateException closed) {
            // The screen was closed meanwhile.
        }
    }

    /** Fill the view without stretching what is seen. The camera is on its side when the phone is upright. */
    private void fit(Size size) {
        float across = size.getHeight();
        float down = size.getWidth();
        float scale = Math.max(getWidth() / across, getHeight() / down);
        Matrix matrix = new Matrix();
        matrix.setScale(across * scale / getWidth(), down * scale / getHeight(), getWidth() / 2f, getHeight() / 2f);
        setTransform(matrix);
    }

    @Override
    public boolean onSurfaceTextureDestroyed(SurfaceTexture texture) {
        isDone = true;
        worker.post(() -> {
            if (camera != null) {
                camera.close();
            }
            if (reader != null) {
                reader.close();
            }
            thread.quitSafely();
        });
        return true;
    }

    @Override
    public void onSurfaceTextureSizeChanged(SurfaceTexture texture, int width, int height) {}

    @Override
    public void onSurfaceTextureUpdated(SurfaceTexture texture) {}
}
