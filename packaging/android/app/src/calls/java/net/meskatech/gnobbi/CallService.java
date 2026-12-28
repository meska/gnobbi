package net.meskatech.gnobbi;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.media.AudioAttributes;
import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.util.Log;

/**
 * Runs for the length of a voice call: keeps the microphone while the app is away (foreground service) and sends the sound to a
 * headset when there is one, else to the loudspeaker. Started and stopped by the engine over JNI (matrix-desktop/src/call.rs).
 */
public class CallService extends Service {
    private static final String CHANNEL = "calls";
    private static final String STOP = "stop";
    private static final int ID = 0x4341;

    static volatile boolean running;

    private static native void nativeInit(Context context);

    static void start(Context context, String title) {
        System.loadLibrary("gnobbi"); // NativeActivity's own load does not bind Java native methods
        nativeInit(context.getApplicationContext());
        context.startForegroundService(new Intent(context, CallService.class).putExtra("title", title));
    }

    /** As a start command, not stopService: it queues behind a start still pending, which must reach startForeground. */
    static void stop(Context context) {
        context.startService(new Intent(context, CallService.class).setAction(STOP));
    }

    private AudioManager audio;
    private AudioFocusRequest focus;
    private final AudioDeviceCallback devices = new AudioDeviceCallback() {
        @Override public void onAudioDevicesAdded(AudioDeviceInfo[] added) { route(); }
        @Override public void onAudioDevicesRemoved(AudioDeviceInfo[] removed) { route(); }
    };

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null || STOP.equals(intent.getAction())) {
            stopSelf();
            return START_NOT_STICKY;
        }
        NotificationManager manager = getSystemService(NotificationManager.class);
        String title = intent.getStringExtra("title");
        manager.createNotificationChannel(new NotificationChannel(CHANNEL, title, NotificationManager.IMPORTANCE_LOW));
        Notification notification = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.mipmap.ic_launcher_foreground)
                .setContentTitle(title)
                .setCategory(Notification.CATEGORY_CALL)
                .setOngoing(true)
                .setContentIntent(PendingIntent.getActivity(this, 0, new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE))
                .build();
        try {
            if (Build.VERSION.SDK_INT >= 30) startForeground(ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE);
            else startForeground(ID, notification);
        } catch (RuntimeException e) { // refused (no microphone permission): the call goes on while the app is on screen
            Log.w("Gnobbi", "call service not in foreground", e);
        }
        if (audio == null) takeAudio();
        running = true;
        RingConnectionService.soundStarted();
        return START_NOT_STICKY;
    }

    private void takeAudio() {
        audio = getSystemService(AudioManager.class);
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                .setAudioAttributes(new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
                .build();
        audio.requestAudioFocus(focus);
        audio.setMode(AudioManager.MODE_IN_COMMUNICATION);
        audio.registerAudioDeviceCallback(devices, new Handler(Looper.getMainLooper())); // fires once for what is there: the first route
    }

    /** Headsets in the order they are preferred. 26 = TYPE_BLE_HEADSET (API 31). */
    private static final int[] HEADSETS = {26, AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_WIRED_HEADSET,
            AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_USB_HEADSET};

    /** The type to use among those there: the first headset, else the loudspeaker. */
    static int pick(int[] there) {
        for (int wanted : HEADSETS) for (int type : there) if (type == wanted) return wanted;
        return AudioDeviceInfo.TYPE_BUILTIN_SPEAKER;
    }

    @SuppressWarnings("deprecation") // the only way below Android 12
    private void route() {
        if (Build.VERSION.SDK_INT >= 31) {
            int[] there = audio.getAvailableCommunicationDevices().stream().mapToInt(AudioDeviceInfo::getType).toArray();
            int wanted = pick(there);
            for (AudioDeviceInfo device : audio.getAvailableCommunicationDevices()) {
                if (device.getType() == wanted) {
                    audio.setCommunicationDevice(device);
                    return;
                }
            }
            return;
        }
        AudioDeviceInfo[] outputs = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS);
        int[] there = new int[outputs.length];
        for (int i = 0; i < outputs.length; i++) there[i] = outputs[i].getType();
        int wanted = pick(there);
        boolean bluetooth = wanted == AudioDeviceInfo.TYPE_BLUETOOTH_SCO;
        if (bluetooth) audio.startBluetoothSco();
        else audio.stopBluetoothSco();
        audio.setBluetoothScoOn(bluetooth);
        audio.setSpeakerphoneOn(wanted == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER);
    }

    @SuppressWarnings("deprecation")
    @Override
    public void onDestroy() {
        if (audio != null) {
            audio.unregisterAudioDeviceCallback(devices);
            if (Build.VERSION.SDK_INT >= 31) audio.clearCommunicationDevice();
            else {
                audio.stopBluetoothSco();
                audio.setSpeakerphoneOn(false);
            }
            audio.setMode(AudioManager.MODE_NORMAL);
            audio.abandonAudioFocusRequest(focus);
        }
        running = false;
        RingConnectionService.soundEnded();
        super.onDestroy();
    }
}
