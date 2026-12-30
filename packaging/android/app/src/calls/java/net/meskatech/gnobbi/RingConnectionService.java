package net.meskatech.gnobbi;

import android.media.AudioDeviceInfo;
import android.os.Handler;
import android.os.Looper;
import android.telecom.CallAudioState;
import android.telecom.Connection;
import android.telecom.ConnectionRequest;
import android.telecom.ConnectionService;
import android.telecom.DisconnectCause;
import android.telecom.PhoneAccountHandle;
import android.util.Log;

/**
 * The call as Telecom knows it (self-managed): it rings here, stays active while CallService carries the sound, and ends with it.
 * Telecom may hang it up (car, watch, another call). One at a time, on the main thread.
 */
public class RingConnectionService extends ConnectionService {
    /** An answered call whose sound never started (no microphone, sign-in lost) is given up. */
    private static final long ANSWER_LIMIT_MS = 60_000;

    private static final Handler main = new Handler(Looper.getMainLooper());
    private static final Runnable giveUp = () -> end(DisconnectCause.ERROR);
    private static Call call;
    private static boolean answered;

    private static final class Call extends Connection {
        @Override
        public void onAnswer() { // a headset or a watch
            RingService.Ring ring = RingService.ringing;
            if (ring != null) app.startActivity(RingService.answerIntent(app, ring.push));
        }

        @Override
        public void onReject() {
            RingService.decline();
        }

        @Override
        public void onDisconnect() {
            if (!answered) {
                RingService.decline();
                return;
            }
            try {
                Calls.nativeOnHangUp();
            } catch (UnsatisfiedLinkError e) {
                Log.w("Gnobbi", "hang up not delivered to the engine");
            }
            end(DisconnectCause.LOCAL);
        }

        private android.content.Context app;
    }

    @Override
    public Connection onCreateIncomingConnection(PhoneAccountHandle account, ConnectionRequest request) {
        if (RingService.ringing == null) {
            return Connection.createFailedConnection(new DisconnectCause(DisconnectCause.CANCELED));
        }
        Call c = new Call();
        c.app = getApplicationContext();
        c.setConnectionProperties(Connection.PROPERTY_SELF_MANAGED);
        c.setAudioModeIsVoip(true);
        c.setCallerDisplayName(RingService.ringing.caller, android.telecom.TelecomManager.PRESENTATION_ALLOWED);
        c.setRinging();
        answered = false;
        call = c;
        return c;
    }

    @Override
    public void onCreateIncomingConnectionFailed(PhoneAccountHandle account, ConnectionRequest request) {
        Log.w("Gnobbi", "call refused by Telecom");
        RingService.refused();
    }

    /** A call Telecom holds is routed by Telecom: tell it the device CallService picked (AudioDeviceInfo type). */
    @SuppressWarnings("deprecation")
    static void route(int type) {
        if (call == null || !answered) return;
        call.setAudioRoute(type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER ? CallAudioState.ROUTE_SPEAKER
                : type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE || type == AudioDeviceInfo.TYPE_WIRED_HEADSET
                        || type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES || type == AudioDeviceInfo.TYPE_USB_HEADSET
                        ? CallAudioState.ROUTE_WIRED_OR_EARPIECE : CallAudioState.ROUTE_BLUETOOTH);
    }

    /** Where Telecom sends the answered call (a CallAudioState route), 0 when it holds none. */
    @SuppressWarnings("deprecation")
    static int route() {
        Call c = call;
        CallAudioState state = c == null || !answered ? null : c.getCallAudioState();
        return state == null ? 0 : state.getRoute();
    }

    static void answered() {
        answered = true;
        if (call != null) call.setActive();
        main.postDelayed(giveUp, ANSWER_LIMIT_MS);
    }

    /** CallService runs: the answered call has its sound. */
    static void soundStarted() {
        main.removeCallbacks(giveUp);
    }

    /** CallService ended. */
    static void soundEnded() {
        if (answered) end(DisconnectCause.LOCAL);
    }

    static void end(int cause) {
        main.removeCallbacks(giveUp);
        answered = false;
        if (call == null) return;
        call.setDisconnected(new DisconnectCause(cause));
        call.destroy();
        call = null;
    }
}
