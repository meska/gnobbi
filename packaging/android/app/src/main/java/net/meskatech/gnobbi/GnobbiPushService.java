package net.meskatech.gnobbi;

import android.content.Context;
import android.util.Log;
import com.google.firebase.messaging.FirebaseMessagingService;
import com.google.firebase.messaging.RemoteMessage;

public final class GnobbiPushService extends FirebaseMessagingService {
    @Override
    public void onNewToken(String token) {
        if (PushProvider.unifiedPushChosen(this)) return; // a rotated FCM token must not replace the UnifiedPush pusher
        Native.onToken(token);
    }

    /** Only a foreground activity can show the room: the engine's flag is not cleared when the app goes to the background. */
    static boolean roomOnScreen(boolean resumed, boolean engineSaysVisible) {
        return resumed && engineSaysVisible;
    }

    @Override
    public void onMessageReceived(RemoteMessage message) {
        // A push without high priority may not be allowed to ring a call (no service start from the background).
        if (message.getPriority() != RemoteMessage.PRIORITY_HIGH) Log.i("Gnobbi", "push delivered with priority " + message.getPriority());
        deliver(this, PushPayload.parse(message.getData()));
    }

    /** What every push service does with a parsed push (FCM here, UnifiedPush in the direct build). */
    static void deliver(Context ctx, PushPayload p) {
        if (p == null || roomOnScreen(MainActivity.resumed, Native.isRoomVisible(p.account, p.roomId))) return;
        String alert = Native.alert(ctx, p);
        if (!Calls.ring(ctx, p, alert)) Notifier.show(ctx, p, false, alert);
    }
}
