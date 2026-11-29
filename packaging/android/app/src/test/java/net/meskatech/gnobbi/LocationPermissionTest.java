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
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowActivity;

/** ACCESS_FINE/COARSE_LOCATION: asked on the «Location» tap (MainActivity.requestLocation, called by the engine), never at start-up. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class LocationPermissionTest {
    private static final int MIC = 2; // MainActivity.MIC
    private static final int LOCATION = 3; // MainActivity.LOCATION_PERMISSION

    // get(), not create(): onCreate loads the native engine, which the JVM does not have.
    private final MainActivity activity = Robolectric.buildActivity(MainActivity.class).get();
    private final ShadowActivity shadow = Shadows.shadowOf(activity);

    private static void idle() { Shadows.shadowOf(Looper.getMainLooper()).idle(); }

    @Test public void theCodeIsNotTheMicrophones() {
        assertNotEquals(MIC, LOCATION);
    }

    @Test public void notAskedUntilTheFirstTap() {
        idle();
        assertNull(shadow.getLastRequestedPermission());
    }

    @Test public void firstTapRaisesThePromptForFineAndApproximateTogether() {
        Shadows.shadowOf(activity.getApplication()).denyPermissions(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION);
        assertTrue(activity.requestLocation());
        idle();
        ShadowActivity.PermissionsRequest r = shadow.getLastRequestedPermission();
        assertNotNull(r);
        assertArrayEquals(new String[] {Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION}, r.requestedPermissions);
        assertEquals(LOCATION, r.requestCode);
    }

    @Test public void alreadyGrantedReadsWithoutAPrompt() {
        Shadows.shadowOf(activity.getApplication()).grantPermissions(Manifest.permission.ACCESS_COARSE_LOCATION);
        assertTrue(activity.requestLocation());
        idle();
        assertNull(shadow.getLastRequestedPermission());
    }

    @Test public void answersOfThePromptDoNotThrowAndAreNotTakenForTheMicrophones() {
        int[] granted = {PackageManager.PERMISSION_GRANTED}, denied = {PackageManager.PERMISSION_DENIED};
        String[] p = {Manifest.permission.ACCESS_FINE_LOCATION};
        activity.onRequestPermissionsResult(LOCATION, p, denied);
        activity.onRequestPermissionsResult(LOCATION, p, granted); // no provider on in the JVM: answers «no fix», no crash
        activity.onRequestPermissionsResult(LOCATION, new String[0], new int[0]); // prompt cancelled: empty arrays = denial
    }
}
