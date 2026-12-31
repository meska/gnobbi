package net.meskatech.gnobbi;

import android.content.Context;
import android.util.Log;

/** Bridge to libgnobbi.so: Java_net_meskatech_gnobbi_Native_nativeOnToken / _nativeOnOpen in crates/matrix-desktop/src/push.rs. */
final class Native {
    private Native() {}

    /** `BuildConfig.SELF_UPDATE`, read by the Rust updater (update/android.rs): true only in the `direct` flavor. */
    static boolean selfUpdate() {
        return BuildConfig.SELF_UPDATE;
    }

    /** The signer check alone, right after the download; installApk repeats it. */
    static boolean apkSigned(Context ctx, String path) {
        return BuildConfig.SELF_UPDATE && SelfUpdate.sameSigner(ctx, new java.io.File(path));
    }

    /** Verifies the signer of a staged APK and opens the system installer: one of the SelfUpdate codes. Refuses in the Play build. */
    static int installApk(Context ctx, String path) {
        return BuildConfig.SELF_UPDATE ? SelfUpdate.install(ctx, path) : SelfUpdate.UNAVAILABLE;
    }

    private static native void nativeOnPermission();

    private static native void nativeOnMicPermission(boolean granted);

    private static native void nativeOnPicked(String paths);

    private static native void nativeOnLocation(int status, double lat, double lon, double accuracy);

    private static native void nativeOnShot(String path);

    private static native void nativeOnToken(String token);

    private static native void nativeOnUnifiedEndpoint(String endpoint);

    private static native void nativeOnOpen(String account, String room, String event);

    private static native void nativeShareBegin(String text, String shortcut);

    private static native void nativeShareFile(String path, String mime, String name);

    private static native void nativeShareEnd();

    private static native boolean nativeIsRoomVisible(String account, String room);

    private static native String nativeAlert(Context ctx, String filesDir, String account, String room, String event);

    /**
     * What to post for a push, from the engine (fetch + decrypt, preview and switch rules in Rust): "" is the generic text, also when
     * the library is missing or the engine fails. Blocks up to about 8 s; call it from onMessageReceived only.
     */
    static String alert(Context ctx, PushPayload p) {
        try {
            System.loadLibrary("gnobbi");
            String a = nativeAlert(ctx.getApplicationContext(), ctx.getFilesDir().getCanonicalPath(), p.account, p.roomId, p.eventId == null ? "" : p.eventId); // "": a null would fail before the engine checks the switch
            return a == null ? "" : a;
        } catch (UnsatisfiedLinkError | java.io.IOException e) {
            return "";
        }
    }

    /** True when the user is reading that room right now; false (show the notification) when the engine is not loaded. */
    static boolean isRoomVisible(String account, String room) {
        try {
            System.loadLibrary("gnobbi");
            return nativeIsRoomVisible(account, room);
        } catch (UnsatisfiedLinkError e) {
            return false;
        }
    }
    private static native void nativeOnUiMode(int uiMode);

    private static native void nativeOnText(String text);

    private static native void nativeOnKey(int keyCode);

    private static native void nativeOnPaste(String text);

    private static native boolean nativeOnContent(String mime, byte[] bytes);

    private static native void nativeOnAutofill(String user, String password);

    /** Hands the FCM token to the engine (first token and every onNewToken); a missing library must not crash the service. */
    static void onToken(String token) {
        try {
            System.loadLibrary("gnobbi");
            nativeOnToken(token);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "token not delivered to the engine: native side unavailable");
        }
    }

    /** A UnifiedPush endpoint (first one and every change): the engine finds the distributor's gateway and registers the pusher. */
    static void onUnifiedEndpoint(String endpoint) {
        try {
            System.loadLibrary("gnobbi");
            nativeOnUnifiedEndpoint(endpoint);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "endpoint not delivered to the engine: native side unavailable");
        }
    }

    /** Tells the engine which account, room and message a notification tap asked for (cold start, background or foreground). */
    static void onOpen(String account, String room, String event) {
        try {
            System.loadLibrary("gnobbi");
            nativeOnOpen(account, room, event);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "tap not delivered to the engine: native side unavailable");
        }
    }

    /** POST_NOTIFICATIONS is granted: the engine switches Notifications on if the user never chose. */
    static void onPermission() {
        try {
            System.loadLibrary("gnobbi");
            nativeOnPermission();
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "permission not delivered to the engine: native side unavailable");
        }
    }

    /** The files copied from the system picker (none: closed); the engine reads them and adds them to the preview. */
    static void onPicked(String[] paths) {
        try {
            System.loadLibrary("gnobbi");
            nativeOnPicked(String.join("\n", paths));
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "pick not delivered to the engine: native side unavailable");
        }
    }

    /** The camera app's picture for the verification code (empty path: none); the engine reads and deletes it. */
    static void onShot(String path) {
        try {
            System.loadLibrary("gnobbi");
            nativeOnShot(path);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "picture not delivered to the engine: native side unavailable");
            new java.io.File(path).delete(); // the engine would have deleted it; nobody else will
        }
    }

    /** The answer to the RECORD_AUDIO prompt raised by the first tap on the microphone. */
    static void onMicPermission(boolean granted) {
        try {
            System.loadLibrary("gnobbi");
            nativeOnMicPermission(granted);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "mic permission not delivered to the engine: native side unavailable");
        }
    }

    /** Soft-keyboard text (any Unicode) for the focused field. */
    static void onText(String text) {
        try {
            System.loadLibrary("gnobbi");
            nativeOnText(text);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "text not delivered to the engine: native side unavailable");
        }
    }

    /** The keyboard's «Paste»: the clipboard text for the focused field. */
    static void onPaste(String text) {
        try {
            System.loadLibrary("gnobbi");
            nativeOnPaste(text);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "paste not delivered to the engine: native side unavailable"); // never the text
        }
    }

    /** A file the keyboard committed (GIF/WebP/PNG, at most 25 MiB, already read); false if the engine refused it or is missing. */
    static boolean onContent(String mime, byte[] bytes) {
        try {
            System.loadLibrary("gnobbi");
            return nativeOnContent(mime, bytes);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "content not delivered to the engine: native side unavailable");
            return false;
        }
    }

    /** The Autofill service filled the sign-in form (null: that field was not part of the answer). */
    static void onAutofill(String user, String password) {
        try {
            System.loadLibrary("gnobbi");
            nativeOnAutofill(user, password);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "autofill not delivered to the engine: native side unavailable"); // never the values
        }
    }

    /** Soft-keyboard editing key (android.view.KeyEvent code). */
    static void onKey(int keyCode) {
        try {
            System.loadLibrary("gnobbi");
            nativeOnKey(keyCode);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "key not delivered to the engine: native side unavailable");
        }
    }

    /** `Configuration.uiMode`: its night bits tell the engine whether the phone is in dark mode (winit does not report it). */
    static int uiMode(Context ctx) {
        return ctx.getResources().getConfiguration().uiMode;
    }

    static void onUiMode(int uiMode) {
        try {
            System.loadLibrary("gnobbi");
            nativeOnUiMode(uiMode);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "ui mode not delivered to the engine: native side unavailable");
        }
    }

    /** The one position reading of «Location»: status 0 = fix, 1 = permission refused, 2 = no fix; accuracy in metres, -1 unknown. */
    static void onLocation(int status, double lat, double lon, double accuracy) {
        try {
            System.loadLibrary("gnobbi");
            nativeOnLocation(status, lat, lon, accuracy);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "location not delivered to the engine: native side unavailable");
        }
    }

    /** An incoming share starts: its text (may be null) and the Direct Share tile that was tapped (may be null). */
    static void shareBegin(String text, String shortcut) {
        try {
            System.loadLibrary("gnobbi");
            nativeShareBegin(text, shortcut);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "share not delivered to the engine: native side unavailable");
        }
    }

    /** One shared file, already copied to `path`. */
    static void shareFile(String path, String mime, String name) {
        try {
            System.loadLibrary("gnobbi");
            nativeShareFile(path, mime, name);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "shared file not delivered to the engine: native side unavailable");
        }
    }

    /** The share is complete: the window shows its sheet. */
    static void shareEnd() {
        try {
            System.loadLibrary("gnobbi");
            nativeShareEnd();
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "share not delivered to the engine: native side unavailable");
        }
    }
}
