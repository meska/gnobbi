package net.meskatech.gnobbi;

import android.app.NotificationManager;
import android.content.Context;
import android.content.Intent;
import android.util.Log;

/** An incoming call on a `calls` package: the push rings it (RingService), the engine hears what the user chose. */
final class Calls {
    static final String EXTRA_ANSWER = "gnobbi_answer";

    private Calls() {}

    static native void nativeOnAnswer(String account, String room, String event, String caller);

    static native void nativeOnHangUp();

    /** Blocks on the network. */
    static native void nativeDecline(Context ctx, String filesDir, String account, String room, String event);

    /**
     * True when the push was a call ({@code alert} "R" + milliseconds left + newline + caller, see Alert::wire) and nothing else
     * must be posted. False also when the system refuses to ring (a push without high priority may not start a service): the
     * usual notification then says something arrived.
     */
    static boolean ring(Context ctx, PushPayload p, String alert) {
        int nl = alert.indexOf('\n');
        if (!alert.startsWith("R") || nl < 2) return false;
        long left;
        try {
            left = Long.parseLong(alert.substring(1, nl));
        } catch (NumberFormatException e) {
            return false;
        }
        // The app on screen shows the incoming card itself.
        if (left <= 0 || MainActivity.resumed) return true;
        if (CallService.running) return false; // one call at a time: the usual notification
        NotificationManager nm = ctx.getSystemService(NotificationManager.class);
        if (nm == null || !nm.areNotificationsEnabled()) return true;
        try {
            ctx.startForegroundService(RingService.intent(ctx, p, alert.substring(nl + 1), left));
            return true;
        } catch (RuntimeException e) {
            Log.w("Gnobbi", "call not rung: the system refused the service (" + e.getClass().getSimpleName() + ")");
            return false;
        }
    }

    /**
     * «Answer»: MainActivity is exported, so the extras count only when they name the call that is ringing in this process. A
     * forged intent never opens the microphone.
     */
    static boolean answer(Intent intent) {
        if (!intent.getBooleanExtra(EXTRA_ANSWER, false)) return false;
        intent.removeExtra(EXTRA_ANSWER);
        String account = intent.getStringExtra(Notifier.EXTRA_ACCOUNT);
        String room = intent.getStringExtra(Notifier.EXTRA_ROOM);
        String event = intent.getStringExtra(Notifier.EXTRA_EVENT);
        RingService.Ring ring = RingService.ringing; // gone once taken
        if (!RingService.take(account, room, event)) return false;
        try {
            System.loadLibrary("gnobbi");
            nativeOnAnswer(account, room, event, ring.caller == null ? "" : ring.caller);
        } catch (UnsatisfiedLinkError e) {
            Log.w("Gnobbi", "answer not delivered to the engine: native side unavailable");
        }
        return true;
    }

    /** The answer to the camera prompt of a call. */
    static void cameraPermission(Context ctx, boolean granted) {
        CallCamera.permission(ctx, granted);
    }

    /** From the engine: this ring stopped by itself. */
    static void ringOver(Context ctx, String event) {
        RingService.over(event);
    }
}
