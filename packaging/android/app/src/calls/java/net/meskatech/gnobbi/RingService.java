package net.meskatech.gnobbi;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.media.AudioAttributes;
import android.media.RingtoneManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.telecom.DisconnectCause;
import android.telecom.PhoneAccount;
import android.telecom.PhoneAccountHandle;
import android.telecom.TelecomManager;
import android.util.Log;
import androidx.core.app.NotificationCompat;
import androidx.core.app.Person;

/**
 * A call rings: phoneCall foreground service with the CallStyle notification, and the call declared to Telecom as self-managed.
 * One at a time; all its state lives on the main thread.
 */
public class RingService extends Service {
    static final String CHANNEL = "incoming_calls";
    private static final String DECLINE = "decline";
    private static final int ID = 0x5247;

    static final class Ring {
        final PushPayload push;
        final String caller;

        Ring(PushPayload push, String caller) {
            this.push = push;
            this.caller = caller;
        }
    }

    static Ring ringing;
    private static RingService service;
    private static final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable timeout = () -> stop(DisconnectCause.MISSED);

    static Intent intent(Context ctx, PushPayload p, String caller, long left) {
        return new Intent(ctx, RingService.class)
                .putExtra(Notifier.EXTRA_ACCOUNT, p.account)
                .putExtra(Notifier.EXTRA_ROOM, p.roomId)
                .putExtra(Notifier.EXTRA_EVENT, p.eventId)
                .putExtra("caller", caller)
                .putExtra("left", left);
    }

    static Intent declineIntent(Context ctx) {
        return new Intent(ctx, RingService.class).setAction(DECLINE);
    }

    static Intent answerIntent(Context ctx, PushPayload p) {
        return new Intent(ctx, MainActivity.class)
                .setFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .putExtra(Notifier.EXTRA_ACCOUNT, p.account)
                .putExtra(Notifier.EXTRA_ROOM, p.roomId)
                .putExtra(Notifier.EXTRA_EVENT, p.eventId)
                .putExtra(Calls.EXTRA_ANSWER, true);
    }

    private static boolean is(String account, String room, String event) {
        return ringing != null && ringing.push.account.equals(account) && ringing.push.roomId.equals(room)
                && ringing.push.eventId.equals(event);
    }

    /** The user answered this very call: it stops ringing and goes on as an active call. */
    static boolean take(String account, String room, String event) {
        if (!is(account, room, event)) return false;
        RingConnectionService.answered();
        ringing = null;
        if (service != null) service.close();
        return true;
    }

    static void over(String event) {
        main.post(() -> {
            if (ringing != null && ringing.push.eventId.equals(event) && service != null) service.stop(DisconnectCause.REMOTE);
        });
    }

    /** Telecom refused the call (another one is up): nothing rings. */
    static void refused() {
        if (service != null) service.stop(DisconnectCause.ERROR);
    }

    static void decline() {
        if (service != null) service.declineNow();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        service = this;
        if (intent != null && DECLINE.equals(intent.getAction())) {
            declineNow();
            return START_NOT_STICKY;
        }
        PushPayload p = null;
        if (intent != null) {
            java.util.Map<String, String> data = new java.util.HashMap<>();
            for (String key : new String[] {Notifier.EXTRA_ACCOUNT, Notifier.EXTRA_ROOM, Notifier.EXTRA_EVENT}) {
                data.put(key, intent.getStringExtra(key));
            }
            p = PushPayload.parse(data);
        }
        if (p == null) {
            close();
            return START_NOT_STICKY;
        }
        boolean first = ringing == null;
        if (first) ringing = new Ring(p, intent.getStringExtra("caller"));
        channel(this);
        // Also for a second push while ringing: every startForegroundService must be answered by startForeground.
        boolean fullScreen = Build.VERSION.SDK_INT < 34 || getSystemService(NotificationManager.class).canUseFullScreenIntent();
        Notification n = notification(this, ringing, fullScreen);
        try {
            if (Build.VERSION.SDK_INT >= 29) startForeground(ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_PHONE_CALL);
            else startForeground(ID, n);
        } catch (RuntimeException e) {
            Log.w("Gnobbi", "call not rung: " + e.getClass().getSimpleName());
            stop(DisconnectCause.ERROR);
            return START_NOT_STICKY;
        }
        if (first) {
            // The message notification of the same room, if the sync got there first, would sit beside the call.
            getSystemService(NotificationManager.class).cancel(Notifier.tag(ringing.push), 0);
            main.postDelayed(timeout, intent.getLongExtra("left", 0));
            tellTelecom();
        }
        return START_NOT_STICKY;
    }

    private void tellTelecom() {
        try {
            TelecomManager telecom = getSystemService(TelecomManager.class);
            PhoneAccountHandle handle = new PhoneAccountHandle(new ComponentName(this, RingConnectionService.class), "gnobbi");
            telecom.registerPhoneAccount(PhoneAccount.builder(handle, getString(R.string.app_name))
                    .setCapabilities(PhoneAccount.CAPABILITY_SELF_MANAGED).build());
            telecom.addNewIncomingCall(handle, null);
        } catch (RuntimeException e) { // a device without telephony services: the notification still rings
            Log.w("Gnobbi", "call not declared to Telecom: " + e.getClass().getSimpleName());
        }
    }

    static void channel(Context ctx) {
        NotificationChannel channel = new NotificationChannel(CHANNEL, ctx.getString(R.string.channel_calls), NotificationManager.IMPORTANCE_HIGH);
        channel.setSound(RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE), new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE)
                .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build());
        channel.enableVibration(true);
        channel.setVibrationPattern(new long[] {0, 1000, 1000});
        ctx.getSystemService(NotificationManager.class).createNotificationChannel(channel);
    }

    /** Full screen only when the system allows it (Android 14: the user or Play may not); else the heads-up with the same buttons. */
    static Notification notification(Context ctx, Ring ring, boolean fullScreen) {
        int flags = PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT;
        PendingIntent answer = PendingIntent.getActivity(ctx, ID, answerIntent(ctx, ring.push), flags);
        PendingIntent decline = PendingIntent.getService(ctx, ID, declineIntent(ctx), flags);
        PendingIntent screen = PendingIntent.getActivity(ctx, ID + 1, new Intent(ctx, RingActivity.class), flags);
        String name = ring.caller == null || ring.caller.isEmpty() ? ctx.getString(R.string.app_name) : ring.caller;
        NotificationCompat.Builder b = new NotificationCompat.Builder(ctx, CHANNEL)
                .setSmallIcon(R.mipmap.ic_launcher_foreground)
                .setCategory(NotificationCompat.CATEGORY_CALL)
                .setPriority(NotificationCompat.PRIORITY_MAX)
                .setOngoing(true)
                .setContentIntent(screen)
                .setStyle(NotificationCompat.CallStyle.forIncomingCall(new Person.Builder().setName(name).build(), decline, answer))
                .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE);
        if (fullScreen) b.setFullScreenIntent(screen, true);
        Notification n = b.build();
        n.flags |= Notification.FLAG_INSISTENT; // the ringtone loops until the call is over
        return n;
    }

    private void declineNow() {
        Ring ring = ringing;
        if (ring == null) {
            close();
            return;
        }
        RingConnectionService.end(DisconnectCause.REJECTED);
        silence();
        Context ctx = getApplicationContext();
        // The service stays up (not in the foreground) until the refusal is out.
        new Thread(() -> {
            try {
                System.loadLibrary("gnobbi");
                Calls.nativeDecline(ctx, ctx.getFilesDir().getCanonicalPath(), ring.push.account, ring.push.roomId, ring.push.eventId);
            } catch (UnsatisfiedLinkError | java.io.IOException e) {
                Log.w("Gnobbi", "decline not sent: native side unavailable");
            }
            main.post(() -> {
                if (ringing == null) stopSelf();
            });
        }, "call-decline").start();
    }

    private void silence() {
        ringing = null;
        main.removeCallbacks(timeout);
        RingActivity.close();
        stopForeground(STOP_FOREGROUND_REMOVE);
    }

    private void close() {
        silence();
        stopSelf();
    }

    private void stop(int cause) {
        RingConnectionService.end(cause);
        close();
    }

    @Override
    public void onDestroy() {
        main.removeCallbacks(timeout);
        if (service == this) service = null;
        super.onDestroy();
    }
}
