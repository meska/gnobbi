package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.Manifest;
import android.content.pm.PackageManager;
import android.os.Looper;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.shadows.ShadowActivity;
import org.robolectric.shadows.ShadowLog;
import org.robolectric.annotation.Config;

/** RECORD_AUDIO: asked on the microphone tap (MainActivity.requestMic, called by the engine), never at start-up. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class MicPermissionTest {
    private static final int MIC = MainActivity.MIC;
    private static final String LOST = "mic permission not delivered to the engine"; // Native.onMicPermission on the JVM (no native library)

    // get(), not create(): onCreate loads the native engine, which the JVM does not have.
    private final MainActivity activity = Robolectric.buildActivity(MainActivity.class).get();
    private final ShadowActivity shadow = Shadows.shadowOf(activity);

    private static void idle() { Shadows.shadowOf(Looper.getMainLooper()).idle(); }

    @Test public void notAskedUntilTheFirstTap() {
        idle();
        assertNull(shadow.getLastRequestedPermission());
    }

    @Test public void firstTapRaisesThePromptAndAnswersNotYet() {
        Shadows.shadowOf(activity.getApplication()).denyPermissions(Manifest.permission.RECORD_AUDIO);
        assertFalse(activity.requestMic());
        idle();
        ShadowActivity.PermissionsRequest r = shadow.getLastRequestedPermission();
        assertNotNull(r);
        assertArrayEquals(new String[] {Manifest.permission.RECORD_AUDIO}, r.requestedPermissions);
        assertEquals(MIC, r.requestCode);
    }

    @Test public void alreadyGrantedAnswersYesWithoutAPrompt() {
        Shadows.shadowOf(activity.getApplication()).grantPermissions(Manifest.permission.RECORD_AUDIO);
        assertTrue(activity.requestMic());
        idle();
        assertNull(shadow.getLastRequestedPermission());
    }

    @Test public void everyTapWhileDeniedAsksAgainSoAPermanentDenialStaysAnswered() {
        // «Don't ask again» makes the system answer «denied» at once: the engine must get that answer on every tap.
        Shadows.shadowOf(activity.getApplication()).denyPermissions(Manifest.permission.RECORD_AUDIO);
        ShadowActivity.PermissionsRequest previous = null;
        for (int i = 0; i < 3; i++) {
            assertFalse(activity.requestMic());
            idle();
            ShadowActivity.PermissionsRequest r = shadow.getLastRequestedPermission();
            assertNotNull("tap " + i, r);
            assertNotSame("tap " + i + " raised no new request", previous, r); // each request is a new object: a stale one would repeat
            previous = r;
        }
    }

    private boolean delivered() {
        return ShadowLog.getLogsForTag("Gnobbi").stream().anyMatch(l -> l.msg.contains(LOST));
    }

    private void answer(int code, int... results) {
        ShadowLog.clear();
        activity.onRequestPermissionsResult(code, new String[] {Manifest.permission.RECORD_AUDIO}, results);
    }

    @Test public void grantAndDenialOfTheMicPromptReachTheEngine() {
        answer(MIC, PackageManager.PERMISSION_GRANTED);
        assertTrue(delivered());
        answer(MIC, PackageManager.PERMISSION_DENIED);
        assertTrue(delivered());
    }

    @Test public void otherRequestCodesNeverReachTheMicHandler() {
        answer(MIC + 1, PackageManager.PERMISSION_GRANTED);
        assertFalse(delivered());
        answer(MIC + 1, PackageManager.PERMISSION_DENIED);
        assertFalse(delivered());
    }

    @Test public void anEmptyAnswerIsNotADenial() {
        // A second requestPermissions while the prompt is open (double tap) is answered with empty arrays at once; the prompt is still up.
        answer(MIC);
        assertFalse(delivered());
    }
}
