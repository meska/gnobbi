package net.meskatech.gnobbi;

import android.util.Log;
import java.nio.charset.StandardCharsets;
import org.unifiedpush.android.connector.FailedReason;
import org.unifiedpush.android.connector.PushService;
import org.unifiedpush.android.connector.data.PushEndpoint;
import org.unifiedpush.android.connector.data.PushMessage;

/** Receives the distributor's events: a new endpoint goes to the engine, a message is a Matrix notify body handled like an FCM push. */
public final class UnifiedPushService extends PushService {
    @Override
    public void onNewEndpoint(PushEndpoint endpoint, String instance) {
        Native.onUnifiedEndpoint(endpoint.getUrl());
    }

    @Override
    public void onMessage(PushMessage message, String instance) {
        GnobbiPushService.deliver(this, PushPayload.parseNotify(new String(message.getContent(), StandardCharsets.UTF_8)));
    }

    @Override
    public void onRegistrationFailed(FailedReason reason, String instance) {
        Log.w("Gnobbi", "UnifiedPush registration failed: " + reason);
    }

    @Override
    public void onUnregistered(String instance) {
        // shortcut: the pusher stays until the user picks another provider or switches Notifications off; upgrade if distributors unregister often.
        Log.w("Gnobbi", "UnifiedPush unregistered");
    }
}
