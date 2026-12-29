package net.meskatech.gnobbi;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;

import livekit.org.webrtc.Camera2Enumerator;
import livekit.org.webrtc.CameraVideoCapturer;
import livekit.org.webrtc.CapturerObserver;
import livekit.org.webrtc.EglBase;
import livekit.org.webrtc.SurfaceTextureHelper;
import livekit.org.webrtc.VideoFrame;

import java.nio.ByteBuffer;

/**
 * Our camera in a call: libwebrtc's Camera2 capturer, its pictures handed to the engine (matrix-call/src/camera/android.rs).
 * The engine calls {@link #start} and {@link #stop}; all state lives on the main thread.
 */
public final class CallCamera {
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static long wanted;
    private static boolean wantedBack;
    private static CameraVideoCapturer capturer;
    private static SurfaceTextureHelper helper;
    private static EglBase egl;

    private CallCamera() {}

    private static native void nativeFrame(long id, ByteBuffer y, int strideY, ByteBuffer u, int strideU, ByteBuffer v,
            int strideV, int width, int height, int rotation);

    private static native void nativeFailed(long id);

    public static void start(Context context, long id, boolean back) {
        MAIN.post(() -> {
            release();
            wanted = id;
            wantedBack = back;
            if (context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) open(context);
            else if (!MainActivity.requestCamera(MainActivity.CALL_CAMERA)) failed(id);
        });
    }

    public static void stop(long id) {
        MAIN.post(() -> {
            if (id != wanted) return;
            wanted = 0;
            release();
        });
    }

    /** The answer to the prompt raised by {@link #start}, on the main thread. */
    static void permission(Context context, boolean granted) {
        if (wanted == 0) return;
        if (granted) open(context);
        else failed(wanted);
    }

    /** Front unless {@code back}; the first camera when the wanted side is not there. */
    static String pick(String[] names, boolean[] backFacing, boolean back) {
        for (int i = 0; i < names.length; i++) if (backFacing[i] == back) return names[i];
        return names.length > 0 ? names[0] : null;
    }

    private static void failed(long id) {
        try {
            nativeFailed(id);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "camera failure not delivered: native side unavailable");
        }
    }

    private static void open(Context context) {
        long id = wanted;
        if (capturer != null) return;
        try {
            Camera2Enumerator cameras = new Camera2Enumerator(context);
            String[] names = cameras.getDeviceNames();
            boolean[] backFacing = new boolean[names.length];
            for (int i = 0; i < names.length; i++) backFacing[i] = cameras.isBackFacing(names[i]);
            String name = pick(names, backFacing, wantedBack);
            if (name == null) {
                failed(id);
                return;
            }
            egl = EglBase.create();
            helper = SurfaceTextureHelper.create("call-camera", egl.getEglBaseContext());
            capturer = cameras.createCapturer(name, new Events(id));
            capturer.initialize(helper, context, new Pictures(id));
            capturer.startCapture(640, 480, 24);
        } catch (RuntimeException e) {
            Log.w("Gnobbi", "camera not started", e);
            release();
            failed(id);
        }
    }

    private static void release() {
        if (capturer != null) {
            try {
                capturer.stopCapture();
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            capturer.dispose();
            capturer = null;
        }
        if (helper != null) {
            helper.dispose();
            helper = null;
        }
        if (egl != null) {
            egl.release();
            egl = null;
        }
    }

    private static final class Pictures implements CapturerObserver {
        private final long id;

        Pictures(long id) {
            this.id = id;
        }

        @Override public void onCapturerStarted(boolean success) {
            if (!success) failed(id);
        }

        @Override public void onCapturerStopped() {}

        @Override public void onFrameCaptured(VideoFrame frame) {
            VideoFrame.I420Buffer i420 = frame.getBuffer().toI420();
            if (i420 == null) return;
            nativeFrame(id, i420.getDataY(), i420.getStrideY(), i420.getDataU(), i420.getStrideU(), i420.getDataV(),
                    i420.getStrideV(), i420.getWidth(), i420.getHeight(), frame.getRotation());
            i420.release();
        }
    }

    private static final class Events implements CameraVideoCapturer.CameraEventsHandler {
        private final long id;

        Events(long id) {
            this.id = id;
        }

        @Override public void onCameraError(String error) {
            Log.w("Gnobbi", "camera: " + error);
            failed(id);
        }

        @Override public void onCameraDisconnected() {
            failed(id);
        }

        @Override public void onCameraFreezed(String error) {
            failed(id);
        }

        @Override public void onCameraOpening(String name) {}

        @Override public void onFirstFrameAvailable() {}

        @Override public void onCameraClosed() {}
    }
}
