package net.meskatech.gnobbi;

import android.Manifest;
import android.app.NativeActivity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.database.Cursor;
import android.location.Location;
import android.location.LocationListener;
import android.location.LocationManager;
import android.os.Handler;
import android.os.Looper;
import android.os.Process;
import android.os.Bundle;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import android.util.Log;
import android.webkit.MimeTypeMap;
import android.view.View;
import android.view.Window;
import android.view.WindowInsetsController;
import androidx.core.content.FileProvider;
import android.view.ViewGroup;
import android.widget.Toast;
import com.google.firebase.messaging.FirebaseMessaging;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.function.Consumer;

public class MainActivity extends NativeActivity {
    /** True between onResume and onPause: after onPause no frame runs, so the engine's «room visible» flag would stay stale. */
    static volatile boolean resumed;

    @Override
    protected void onResume() {
        Native.onUiMode(Native.uiMode(this)); // before super: super wakes the Rust thread, which must not draw a frame with a stale mode
        super.onResume();
        resumed = true;
        screenOn.apply(getWindow(), true);
        Notifier.clearVerification(this);
    }

    // Not onResume: there the window has no focus yet and the system still answers a null clip (the wipe would be skipped for good).
    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        focusChanged(this, hasFocus);
    }

    static void focusChanged(Context context, boolean hasFocus) {
        if (hasFocus) wipeIfDue(context);
    }

    @Override
    public void onConfigurationChanged(android.content.res.Configuration config) {
        Native.onUiMode(config.uiMode); // uiMode is in configChanges: no recreation, so this is the only signal
        super.onConfigurationChanged(config);
    }

    /** Called from the engine's thread (JNI) for a request from the user's own device; see {@link Notifier#showVerification}. */
    public void verificationRequest(String title, String text) {
        Notifier.showVerification(this, title, text, resumed);
    }

    public void verificationClear() {
        Notifier.clearVerification(this);
    }

    @Override
    protected void onPause() {
        resumed = false;
        screenOn.apply(getWindow(), false);
        super.onPause();
    }

    /** The engine's wish to keep the screen on, honoured only while the activity is resumed. */
    static final class ScreenOn {
        boolean wanted;

        void apply(Window w, boolean resumed) {
            if (wanted && resumed) w.addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            else w.clearFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        }
    }

    private final ScreenOn screenOn = new ScreenOn();

    /** Called by the engine over JNI (`screen_awake.rs`, the one place that decides). */
    public void keepScreenOn(boolean on) {
        runOnUiThread(() -> {
            screenOn.wanted = on;
            screenOn.apply(getWindow(), resumed);
        });
    }

    /** NativeActivity.onCreate forces an unspecified state over the manifest, and Android then opens the keyboard for ImeView's focus. */
    static void keyboardClosedOnEntry(android.view.Window w) {
        w.setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_HIDDEN | android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
    }

    @Override
    protected void onCreate(Bundle state) {
        shown = new java.lang.ref.WeakReference<>(this);
        super.onCreate(state);
        clearPicked(getCacheDir()); // copies left by a run that ended before reading them
        keyboardClosedOnEntry(getWindow());
        if (Build.VERSION.SDK_INT < 33 || checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) {
            Native.onPermission();
        } else if (state == null) { // cold start only; after two refusals Android stops showing the dialog by itself
            requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, 1);
        }
        ImeView ime = new ImeView(this, new ImeView.Sink() {
            public void text(String s) { Native.onText(s); }
            public void paste(String s) { Native.onPaste(s); }
            public void key(int code) { Native.onKey(code); }
            public void autofill(String user, String password) { Native.onAutofill(user, password); }
            public boolean content(String mime, byte[] bytes) { return Native.onContent(mime, bytes); }
        });
        this.ime = ime;
        addContentView(ime, new ViewGroup.LayoutParams(1, 1));
        ime.requestFocus();
        if (!PushProvider.start(this)) fetchToken();
        if (state == null) { // a recreated activity must not reopen the room nor share again
            deliverTap(getIntent());
            deliverShare(getIntent());
        }
    }

    /** A SEND / SEND_MULTIPLE (system chooser or a Direct Share tile): the engine opens the «Share to…» sheet; the extras are the sender's, so only content:// files are taken. */
    private void deliverShare(Intent intent) {
        if (!ShareIntake.isShare(intent) || (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) return;
        shared = true;
        ShareIntake.deliver(this, intent);
        setIntent(new Intent(Intent.ACTION_MAIN)); // a recreation or a later resume must not take the same share again
    }

    /** Called by the engine over JNI when a share is over (sent or cancelled): a short confirmation, the copies go, and finish() returns to the app the share came from. */
    public void finishShare(String toast) {
        runOnUiThread(() -> {
            ShareIntake.clear(this);
            if (toast != null) Toast.makeText(getApplicationContext(), toast, Toast.LENGTH_SHORT).show();
            finish();
            endProcessSoon(toast == null ? 300 : 2500);
        });
    }

    /** True from the first share: the engine outlives finish() and a NativeActivity cannot start again in this process (the next launch would stay on the splash screen), so the process ends with the share. */
    private volatile boolean shared;
    private final java.util.concurrent.atomic.AtomicBoolean ending = new java.util.concurrent.atomic.AtomicBoolean();

    /** A plain thread: onDestroy blocks the main thread until the native side returns, so a main-thread handler would never run. */
    private void endProcessSoon(long ms) {
        if (!ending.compareAndSet(false, true)) return;
        new Thread(() -> {
            try {
                Thread.sleep(ms);
            } catch (InterruptedException e) {
                // killed anyway
            }
            Process.killProcess(Process.myPid());
        }, "gnobbi-share-end").start();
    }

    @Override
    protected void onDestroy() {
        if (shared && isFinishing()) endProcessSoon(300); // Back or Cancel without finishShare
        super.onDestroy();
    }

    private final Shortcuts shortcuts = new Shortcuts();

    /** Called by the engine over JNI: one Direct Share tile (see `commitShortcuts`). */
    public void addShortcut(String id, String label, int color, String initials, byte[] png) {
        shortcuts.add(this, id, label, color, initials, png);
    }

    /** Called by the engine over JNI: the tiles added since the last call replace the published ones. */
    public void commitShortcuts() {
        try {
            shortcuts.commit(this);
        } catch (RuntimeException e) {
            Log.w("Gnobbi", "Direct Share tiles not published: " + e.getClass().getSimpleName());
        }
    }

    private volatile ImeView ime;

    /** Called by the engine over JNI: the sign-in field with the focus (1 user, 2 password, 0 none) and both rectangles, see ImeView.focusField. */
    public void autofillField(int id, int[] rects) {
        runOnUiThread(() -> { if (ime != null) ime.focusField(id, rects); });
    }

    /** Called by the engine over JNI: what the focused text field takes (ImeView.TEXT, SECRET, URI, EMAIL). */
    public void imeKeyboard(int kind) {
        runOnUiThread(() -> { if (ime != null) ime.setKeyboard(kind); });
    }

    /** Called by the engine over JNI when «Sign in» is pressed. */
    public void autofillValues(String user, String password) {
        runOnUiThread(() -> { if (ime != null) ime.values(user, password); });
    }

    /** Called by the engine over JNI when the sign-in form is gone: signed in (commit) or left. */
    public void autofillEnd(boolean commit) {
        runOnUiThread(() -> { if (ime != null) ime.end(commit); });
    }

    /** Called by the engine over JNI: the Push choice, see PushProvider.providers; empty in the Play build. */
    public String pushProviders() {
        return PushProvider.providers(this);
    }

    /** Called by the engine over JNI: the user picked a provider; empty id is Google (FCM). */
    public void pushSelect(String id) {
        runOnUiThread(() -> {
            if (!PushProvider.select(this, id)) fetchToken();
        });
    }

    /** onNewToken fires only on rotation: after a process restart the engine needs the current token from here. */
    private static void fetchToken() {
        try {
            FirebaseMessaging.getInstance().getToken().addOnCompleteListener(task -> {
                if (task.isSuccessful() && task.getResult() != null) Native.onToken(task.getResult());
                else Log.w("Gnobbi", "FCM getToken failed: " + (task.getException() == null ? "no token" : task.getException().getClass().getSimpleName())); // class only: no token, no message
            });
        } catch (RuntimeException e) {
            Log.w("Gnobbi", "no FCM token: Firebase not configured or Google Play services missing"); // no push, but no crash
        }
    }

    /** The extras come from any app (the activity is exported): the engine validates them (shape, known account, known room). */
    static void deliverTap(Intent intent) {
        // First: it reads the extras removed below. Answered: the engine opens the room itself.
        if (Calls.answer(intent)) {
            intent.removeExtra(Notifier.EXTRA_ACCOUNT);
            return;
        }
        String account = intent.getStringExtra(Notifier.EXTRA_ACCOUNT);
        String room = intent.getStringExtra(Notifier.EXTRA_ROOM);
        if (account == null || room == null) return;
        intent.removeExtra(Notifier.EXTRA_ACCOUNT);
        intent.removeExtra(Notifier.EXTRA_ROOM);
        String event = intent.getStringExtra(Notifier.EXTRA_EVENT);
        intent.removeExtra(Notifier.EXTRA_EVENT);
        Native.onOpen(account, room, event == null ? "" : event);
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(code, permissions, results);
        if (code == MIC) {
            if (results.length == 0) return; // a request overlapping the open prompt, or a cancelled one, is no answer: the next tap asks again
            Native.onMicPermission(results[0] == PackageManager.PERMISSION_GRANTED);
            return;
        }
        if (code == CALL_CAMERA || code == CODE_CAMERA) {
            if (results.length == 0) return; // as for the microphone: no answer
            boolean granted = results[0] == PackageManager.PERMISSION_GRANTED;
            if (code == CALL_CAMERA) Calls.cameraPermission(getApplicationContext(), granted);
            else if (granted) takePhoto(); else Native.onShot("");
            return;
        }
        if (code == LOCATION_PERMISSION) {
            boolean granted = false;
            for (int r : results) granted |= r == PackageManager.PERMISSION_GRANTED; // fine or approximate: either one reads a position
            if (granted) readLocation(); else Native.onLocation(LOCATION_DENIED, 0, 0, -1);
            return;
        }
        if (results.length > 0 && results[0] == PackageManager.PERMISSION_GRANTED) Native.onPermission();
        // Refusal needs no handling here: Notifier.show() re-checks the permission and drops the push silently.
    }

    static final int MIC = 2;

    /** Called by the engine over JNI on the first tap of the microphone: true when RECORD_AUDIO is granted, else the prompt is raised and the answer is Native.onMicPermission. */
    public boolean requestMic() {
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) return true;
        runOnUiThread(() -> requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO}, MIC));
        return false;
    }

    static final int CALL_CAMERA = 4;
    private static final int CODE_CAMERA = 5;
    private static java.lang.ref.WeakReference<MainActivity> shown = new java.lang.ref.WeakReference<>(null);

    /** For a `calls` package's camera: false when there is no window to raise the prompt on. */
    static boolean requestCamera(int code) {
        MainActivity activity = shown.get();
        if (activity == null) return false;
        activity.requestPermissions(new String[] {Manifest.permission.CAMERA}, code);
        return true;
    }

    /** True when this package declares CAMERA and it is not granted: the camera app's intent then fails. */
    private boolean cameraMustBeGranted() {
        if (granted(Manifest.permission.CAMERA)) return false;
        try {
            String[] declared = getPackageManager().getPackageInfo(getPackageName(), PackageManager.GET_PERMISSIONS).requestedPermissions;
            return declared != null && java.util.Arrays.asList(declared).contains(Manifest.permission.CAMERA);
        } catch (PackageManager.NameNotFoundException e) {
            return false;
        }
    }

    private static final int LOCATION_PERMISSION = 3; // MIC is 2
    private static final int LOCATION_DENIED = 1;
    private static final int LOCATION_NONE = 2;
    private static final long LOCATION_TIMEOUT_MS = 20_000;

    /**
     * Called by the engine over JNI: ONE position reading for «Location» in the attach sheet. The permission is asked here, at the
     * moment of use (fine and approximate together, as Android 12+ requires); the answer is Native.onLocation, once. System
     * LocationManager only, no Play Services.
     */
    public boolean requestLocation() {
        runOnUiThread(() -> {
            if (granted(Manifest.permission.ACCESS_FINE_LOCATION) || granted(Manifest.permission.ACCESS_COARSE_LOCATION)) readLocation();
            else requestPermissions(new String[] {Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION}, LOCATION_PERMISSION);
        });
        return true;
    }

    private boolean granted(String permission) {
        return checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED;
    }

    /**
     * The fused provider from Android 12 (it picks GPS or network by itself and answers indoors), else GPS when the precise
     * permission is given, then the network provider: a provider that answers nothing hands over to the next one. One fix or a
     * failure, never both.
     */
    private void readLocation() {
        LocationManager manager = getSystemService(LocationManager.class);
        List<String> providers = new ArrayList<>();
        if (manager != null) {
            if (Build.VERSION.SDK_INT >= 31 && manager.isProviderEnabled(LocationManager.FUSED_PROVIDER)) {
                providers.add(LocationManager.FUSED_PROVIDER);
            } else {
                if (granted(Manifest.permission.ACCESS_FINE_LOCATION) && manager.isProviderEnabled(LocationManager.GPS_PROVIDER)) providers.add(LocationManager.GPS_PROVIDER);
                if (manager.isProviderEnabled(LocationManager.NETWORK_PROVIDER)) providers.add(LocationManager.NETWORK_PROVIDER);
            }
        }
        readFrom(manager, providers, 0);
    }

    private void readFrom(LocationManager manager, List<String> providers, int i) {
        if (i >= providers.size()) {
            Native.onLocation(LOCATION_NONE, 0, 0, -1);
            return;
        }
        Consumer<Location> done = l -> {
            if (l != null) deliver(l);
            else readFrom(manager, providers, i + 1);
        };
        try {
            if (Build.VERSION.SDK_INT >= 30) {
                manager.getCurrentLocation(providers.get(i), null, getMainExecutor(), done); // null on its own timeout
            } else {
                readLocationLegacy(manager, providers.get(i), done);
            }
        } catch (SecurityException e) { // revoked between the check and the call
            Native.onLocation(LOCATION_DENIED, 0, 0, -1);
        }
    }

    /** minSdk 26: no getCurrentLocation; a single update with a timeout of our own. */
    @SuppressWarnings("deprecation")
    private static void readLocationLegacy(LocationManager manager, String provider, Consumer<Location> done) {
        Handler handler = new Handler(Looper.getMainLooper());
        LocationListener[] listener = new LocationListener[1];
        Runnable timeout = () -> {
            manager.removeUpdates(listener[0]);
            done.accept(null);
        };
        listener[0] = new LocationListener() {
            @Override public void onLocationChanged(Location l) {
                handler.removeCallbacks(timeout);
                done.accept(l);
            }
            @Override public void onStatusChanged(String p, int status, android.os.Bundle extras) {}
            @Override public void onProviderEnabled(String p) {}
            @Override public void onProviderDisabled(String p) {}
        };
        manager.requestSingleUpdate(provider, listener[0], Looper.getMainLooper());
        handler.postDelayed(timeout, LOCATION_TIMEOUT_MS);
    }

    private static void deliver(Location l) {
        if (l == null) Native.onLocation(LOCATION_NONE, 0, 0, -1);
        else Native.onLocation(0, l.getLatitude(), l.getLongitude(), l.hasAccuracy() ? l.getAccuracy() : -1);
    }

    /** Called by the engine over JNI with the app theme: dark status/navigation icons on a light theme, light icons on a dark one. */
    public void setBarIcons(boolean lightTheme) {
        runOnUiThread(() -> {
            Window w = getWindow();
            if (Build.VERSION.SDK_INT >= 30) {
                WindowInsetsController c = w.getInsetsController();
                int mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                if (c != null) c.setSystemBarsAppearance(lightTheme ? mask : 0, mask);
            } else {
                View d = w.getDecorView();
                int mask = View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR | View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR; // minSdk 26: both exist
                d.setSystemUiVisibility(lightTheme ? d.getSystemUiVisibility() | mask : d.getSystemUiVisibility() & ~mask);
            }
        });
    }

    /** Called by the engine over JNI: the full-screen viewer's colour for the system bars, 0 when it closes. */
    public void setViewerBars(int argb) {
        runOnUiThread(() -> viewerBars(getWindow(), argb));
    }

    /** Status colour, navigation colour and navigation contrast scrim as they were before the viewer; null when it is closed. */
    private static int[] usualBars;

    // Deprecated and ignored for the colours from Android 15, where the app already draws under the bars.
    @SuppressWarnings("deprecation")
    static void viewerBars(Window w, int argb) {
        boolean open = argb != 0;
        if (open && usualBars == null) {
            boolean scrim = Build.VERSION.SDK_INT >= 29 && w.isNavigationBarContrastEnforced();
            usualBars = new int[] {w.getStatusBarColor(), w.getNavigationBarColor(), scrim ? 1 : 0};
        }
        if (usualBars == null) return;
        w.setStatusBarColor(open ? argb : usualBars[0]);
        w.setNavigationBarColor(open ? argb : usualBars[1]);
        // The three-button bar otherwise lays a grey veil over the colour.
        if (Build.VERSION.SDK_INT >= 29) w.setNavigationBarContrastEnforced(!open && usualBars[2] == 1);
        if (!open) usualBars = null;
    }

    /** Called by the engine over JNI: a received location opens in the system maps app (the `geo:lat,lon?q=lat,lon` URI built by `map_url` in location.rs). */
    public boolean openMap(String geoUri) {
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(geoUri)));
            return true;
        } catch (RuntimeException e) { // no app answers geo:
            Log.w("Gnobbi", "open map failed: " + e.getClass().getSimpleName());
            return false;
        }
    }

    /** Called over JNI by `secret_clip`: the text goes to the clipboard, marked sensitive (no preview, no sync) from API 33. */
    public boolean copySecret(String text, int wipeSeconds) {
        return copySecret(this, text, wipeSeconds);
    }

    /** Called over JNI for the text egui copies (`ctx.copy_text`): plain clip, not flagged sensitive. */
    public boolean copyText(String text) {
        return copy(this, text, false);
    }

    /** Called over JNI by egui's paste and by ImeView: the clipboard's text, null when it holds none. */
    public String clipboardText() {
        return clipboardText(this);
    }

    // getText only: coerceToText would open a copied file's provider or paste its content:// address.
    static String clipboardText(Context context) {
        try {
            android.content.ClipboardManager cm = (android.content.ClipboardManager) context.getSystemService(Context.CLIPBOARD_SERVICE);
            ClipData clip = cm.getPrimaryClip();
            CharSequence text = clip == null || clip.getItemCount() == 0 ? null : clip.getItemAt(0).getText();
            return text == null || text.length() == 0 ? null : text.toString();
        } catch (RuntimeException e) {
            Log.w("Gnobbi", "paste failed: " + e.getClass().getSimpleName());
            return null;
        }
    }

    // The secret clip carries a random label as marker; the wipe runs only if the primary clip still has it (the text is never kept or compared).
    // shortcut: Handler + window-focus check, so a process killed while in the background never wipes; upgrade to WorkManager/AlarmManager if that matters.
    private static volatile String wipeMark; // written by the JNI thread, read by the main one
    private static volatile long wipeDue;

    static boolean copySecret(Context context, String text, int wipeSeconds) {
        String mark = java.util.UUID.randomUUID().toString();
        if (!copy(context, text, true, mark)) return false;
        wipeMark = mark;
        wipeDue = android.os.SystemClock.elapsedRealtime() + wipeSeconds * 1000L;
        Context app = context.getApplicationContext();
        new Handler(Looper.getMainLooper()).postDelayed(() -> wipeIfDue(app), wipeSeconds * 1000L);
        return true;
    }

    static void wipeIfDue(Context context) {
        if (wipeMark == null || android.os.SystemClock.elapsedRealtime() < wipeDue) return;
        try {
            android.content.ClipboardManager cm = (android.content.ClipboardManager) context.getSystemService(Context.CLIPBOARD_SERVICE);
            ClipData clip = cm.getPrimaryClip();
            if (clip == null) return; // API 29+: a background app reads null; the pending wipe is retried when the window gains focus
            String mark = wipeMark;
            wipeMark = null;
            if (!mark.equals(String.valueOf(clip.getDescription().getLabel()))) return;
            if (Build.VERSION.SDK_INT >= 28) cm.clearPrimaryClip();
            else cm.setPrimaryClip(ClipData.newPlainText("", ""));
        } catch (RuntimeException e) {
            Log.w("Gnobbi", "clipboard wipe failed: " + e.getClass().getSimpleName());
        }
    }

    static boolean copy(Context context, String text, boolean sensitive) {
        return copy(context, text, sensitive, null);
    }

    private static boolean copy(Context context, String text, boolean sensitive, String label) {
        try {
            android.content.ClipboardManager cm = (android.content.ClipboardManager) context.getSystemService(Context.CLIPBOARD_SERVICE);
            ClipData clip = ClipData.newPlainText(label, text);
            if (sensitive && Build.VERSION.SDK_INT >= 33) {
                android.os.PersistableBundle extras = new android.os.PersistableBundle();
                extras.putBoolean(android.content.ClipDescription.EXTRA_IS_SENSITIVE, true);
                clip.getDescription().setExtras(extras);
            }
            cm.setPrimaryClip(clip);
            return true;
        } catch (RuntimeException e) {
            Log.w("Gnobbi", "copy failed: " + e.getClass().getSimpleName());
            return false;
        }
    }

    /** Called by the engine over JNI: the received file (with the attachment's name) goes to the system chooser. */
    public boolean shareFile(String path, String name) {
        return share(this, path, name);
    }

    /**
     * The system chooser offers a received file of the engine's temp folder (`video-tmp`, nothing else of the data folder) to other
     * apps through a FileProvider URI named `name` (read access for the chosen app only; the engine deletes the file as for «Open»).
     */
    static boolean share(Context context, String path, String name) {
        try {
            File file = new File(path).getCanonicalFile();
            File dir = file.getParentFile();
            if (dir == null || !"video-tmp".equals(dir.getName())) return false;
            String mime = mimeOf(name);
            Uri uri = FileProvider.getUriForFile(context, "net.meskatech.gnobbi.files", file, name);
            Intent send = new Intent(Intent.ACTION_SEND)
                .setType(mime == null ? "application/octet-stream" : mime)
                .putExtra(Intent.EXTRA_STREAM, uri)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            context.startActivity(Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            return true;
        } catch (java.io.IOException | RuntimeException e) { // a path outside the provider's folders, or no app to take it
            Log.w("Gnobbi", "share failed: " + e.getClass().getSimpleName());
            return false;
        }
    }

    private static String mimeOf(String name) {
        // Not getFileExtensionFromUrl: it gives "" for names with spaces, accents, '+' or brackets.
        int dot = name.lastIndexOf('.');
        return dot < 0 ? null : MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substring(dot + 1).toLowerCase(Locale.ROOT));
    }

    /** Called by the engine over JNI: a tap on a document opens it in the app the system picks for its type; false when none does. */
    public boolean viewFile(String path, String name) {
        return view(this, path, name);
    }

    /** As {@link #share}, but `ACTION_VIEW` with the file's own MIME type: an unknown type or no app is a failure, never a chooser. */
    static boolean view(Context context, String path, String name) {
        try {
            File file = new File(path).getCanonicalFile();
            File dir = file.getParentFile();
            if (dir == null || !"video-tmp".equals(dir.getName())) return false;
            String mime = mimeOf(name);
            if (mime == null) mime = mimeOf(file.getName()); // the name may be «Video» or a caption; the engine chose the file's extension from the event's type
            if (mime == null) return false;
            Uri uri = FileProvider.getUriForFile(context, "net.meskatech.gnobbi.files", file, name);
            context.startActivity(new Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK));
            return true;
        } catch (java.io.IOException | RuntimeException e) { // a path outside the provider's folders, or no app to open it (ActivityNotFoundException)
            Log.w("Gnobbi", "view failed: " + e.getClass().getSimpleName());
            return false;
        }
    }

    private static final int PICK = 0x4750;
    private static final int SAVE = 0x4751;
    /** The preview takes up to 10 files (attach.rs MAX_ITEMS). */
    private static final int PICK_MAX = 10;
    private long pickLimit;

    /**
     * Called by the engine over JNI: the system pickers, no storage permission. mode 0: any file, 1: photo or video, 2: picture.
     * Photo Picker (Android 13+) for 1 and 2, the documents picker for 0 and where there is no Photo Picker. The answer comes
     * from onActivityResult as Native.onPicked: the app's copies of the files, none when the dialog was closed.
     */
    public boolean pickFiles(int mode, boolean many, long limit) {
        runOnUiThread(() -> {
            pickLimit = limit;
            if (mode != 0 && Build.VERSION.SDK_INT >= 33) {
                Intent photos = new Intent(MediaStore.ACTION_PICK_IMAGES);
                if (mode == 2) photos.setType("image/*");
                if (many) photos.putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX, Math.min(PICK_MAX, MediaStore.getPickImagesMaxLimit()));
                try {
                    startActivityForResult(photos, PICK);
                    return;
                } catch (ActivityNotFoundException | SecurityException e) {
                    Log.w("Gnobbi", "no photo picker: " + e.getClass().getSimpleName());
                }
            }
            Intent docs = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, many);
            if (mode != 0) docs.putExtra(Intent.EXTRA_MIME_TYPES, mode == 2 ? new String[] {"image/*"} : new String[] {"image/*", "video/*"});
            try {
                startActivityForResult(docs, PICK);
            } catch (ActivityNotFoundException e) {
                Native.onPicked(new String[0]);
            }
        });
        return true;
    }

    private static final int SHOT = 0x4752;

    /**
     * Called by the engine over JNI: the camera app takes one picture of the other device's verification code. With CAMERA declared
     * (`calls` packages) and not granted the camera intent fails, so it is asked first; without it the camera app has its own.
     * The answer is Native.onShot with the picture's path, empty when closed.
     */
    public boolean takePhoto() {
        runOnUiThread(() -> {
            if (cameraMustBeGranted()) {
                requestPermissions(new String[] {Manifest.permission.CAMERA}, CODE_CAMERA);
                return;
            }
            File dir = new File(getCacheDir(), "shot");
            dir.mkdirs();
            new File(dir, "code.jpg").delete(); // a leftover of a process that died with the camera open
            Uri uri = FileProvider.getUriForFile(this, "net.meskatech.gnobbi.files", new File(dir, "code.jpg"));
            Intent camera = new Intent(MediaStore.ACTION_IMAGE_CAPTURE).putExtra(MediaStore.EXTRA_OUTPUT, uri).addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            camera.setClipData(ClipData.newRawUri("", uri)); // returns void: cannot sit in the chain
            try {
                startActivityForResult(camera, SHOT);
            } catch (ActivityNotFoundException | SecurityException e) {
                Native.onShot("");
            }
        });
        return true;
    }

    /**
     * Called by the engine over JNI: the system «save as» dialog (ACTION_CREATE_DOCUMENT, no storage permission) for a file called
     * `name`. The answer is Native.onPicked with one path, or none when the dialog was closed (see openSave).
     */
    public boolean saveFile(String name) {
        runOnUiThread(() -> {
            try {
                startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType(mimeFor(name)).putExtra(Intent.EXTRA_TITLE, name), SAVE);
            } catch (ActivityNotFoundException | SecurityException e) {
                Native.onPicked(new String[] {UNOPENED});
            }
        });
        return true;
    }

    /** The attachment's type from its file name's extension; unknown or none is a plain binary. */
    static String mimeFor(String name) {
        String ext = name.substring(name.lastIndexOf('.') + 1).toLowerCase(java.util.Locale.ROOT);
        String mime = ext.equals(name) ? null : android.webkit.MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext);
        return mime == null ? "application/octet-stream" : mime;
    }

    /** A path nothing can open: the answer for a chosen document that would not open, so the save fails visibly (a closed dialog answers no path). */
    static final String UNOPENED = "/proc/self/fd/-1";

    /**
     * The chosen document opened for writing (truncated); the descriptor is detached and handed over as a `/proc/self/fd/N` path:
     * the engine writes with std::fs, which cannot take a content:// URI, and `key_export::write_key_file` takes the descriptor over
     * (reopening the path fails with EACCES). Whoever does not reach that write closes it with `save_fd`. shortcut: a save that fails leaves the empty document the dialog created (no JNI path back to delete it); upgrade to DocumentsContract.deleteDocument on a failure answer if that matters.
     */
    static String openSave(ContentResolver resolver, Uri uri) {
        try (android.os.ParcelFileDescriptor fd = resolver.openFileDescriptor(uri, "wt")) {
            return fd == null ? UNOPENED : "/proc/self/fd/" + fd.detachFd();
        } catch (IOException | RuntimeException e) {
            Log.w("Gnobbi", "save: " + e.getClass().getSimpleName());
            return UNOPENED;
        }
    }

    static String[] saveResult(ContentResolver resolver, int result, Intent data) {
        if (result != RESULT_OK) return new String[0];
        Uri uri = data == null ? null : data.getData();
        return new String[] {uri == null ? UNOPENED : openSave(resolver, uri)};
    }

    @Override
    protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        if (code == SHOT) {
            File file = new File(new File(getCacheDir(), "shot"), "code.jpg");
            if (result == RESULT_OK && file.isFile()) {
                Native.onShot(file.getPath());
            } else {
                file.delete(); // cancelled: a half-written file must not stay
                Native.onShot("");
            }
            return;
        }
        if (code == SAVE) {
            ContentResolver resolver = getContentResolver();
            new Thread(() -> Native.onPicked(saveResult(resolver, result, data))).start();
            return;
        }
        if (code != PICK) return;
        List<Uri> uris = new ArrayList<>();
        if (result == RESULT_OK && data != null) {
            ClipData clip = data.getClipData();
            if (clip != null) {
                for (int i = 0; i < clip.getItemCount() && uris.size() < PICK_MAX; i++) uris.add(clip.getItemAt(i).getUri());
            } else if (data.getData() != null) {
                uris.add(data.getData());
            }
        }
        long limit = pickLimit;
        ContentResolver resolver = getContentResolver();
        File root = new File(getCacheDir(), "picked");
        new Thread(() -> Native.onPicked(copyPicked(resolver, root, uris, limit))).start(); // a file may be as big as the server's limit
    }

    static void clearPicked(File cache) {
        deleteTree(new File(cache, "picked"));
    }

    /**
     * Copies each picked item into its own folder of `root` under its display name, at most `limit` bytes each; the previous pick's
     * copies are deleted first (the engine has read them by now). An item that cannot be read or is over the limit leaves an empty
     * file, which the preview reports as «File cannot be attached». Returns one path per item, in order.
     */
    static String[] copyPicked(ContentResolver resolver, File root, List<Uri> uris, long limit) {
        deleteTree(root);
        String[] paths = new String[uris.size()];
        for (int i = 0; i < paths.length; i++) {
            File dir = new File(root, String.valueOf(i));
            dir.mkdirs();
            File file = new File(dir, displayName(resolver, uris.get(i)));
            paths[i] = file.getPath();
            long total = 0;
            try (InputStream in = resolver.openInputStream(uris.get(i)); OutputStream out = new FileOutputStream(file)) {
                byte[] buf = new byte[64 * 1024];
                for (int n; in != null && (n = in.read(buf)) > 0; ) {
                    total += n;
                    if (total > limit) break;
                    out.write(buf, 0, n);
                }
            } catch (IOException | RuntimeException e) {
                total = limit + 1;
            }
            if (total > limit) {
                try { new FileOutputStream(file).close(); } catch (IOException e) { Log.w("Gnobbi", "pick: " + e.getClass().getSimpleName()); }
            }
        }
        return paths;
    }

    /** The name the provider gives the item, as one safe path component (never empty, hidden or with a separator). */
    static String displayName(ContentResolver resolver, Uri uri) {
        String name = uri.getLastPathSegment();
        try (Cursor c = resolver.query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst() && c.getString(0) != null) name = c.getString(0);
        } catch (RuntimeException e) {
            Log.w("Gnobbi", "pick name: " + e.getClass().getSimpleName());
        }
        name = name == null ? "" : name.replaceAll("[/\\\\\\n]", "_").replaceFirst("^\\.+", "");
        return name.isEmpty() ? "file" : name;
    }

    private static void deleteTree(File f) {
        File[] kids = f.listFiles();
        if (kids != null) for (File k : kids) deleteTree(k);
        f.delete();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        deliverTap(intent);
        deliverShare(intent);
    }
}
