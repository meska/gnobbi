package net.meskatech.gnobbi;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;

import android.Manifest;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class CallCameraTest {
    @Test
    public void picksTheSideAskedForElseTheFirstCamera() {
        String[] names = {"0", "1"};
        boolean[] back = {true, false};
        assertEquals("1", CallCamera.pick(names, back, false));
        assertEquals("0", CallCamera.pick(names, back, true));
        assertEquals("0", CallCamera.pick(new String[] {"0"}, new boolean[] {true}, false));
        assertNull(CallCamera.pick(new String[0], new boolean[0], false));
    }

    /** A `calls` package declares CAMERA, so the camera app's intent for the verification code needs it granted. */
    @Test
    public void theCodePictureAsksForTheDeclaredCameraFirst() {
        MainActivity activity = Robolectric.buildActivity(MainActivity.class).get();
        Shadows.shadowOf(activity.getApplication()).denyPermissions(Manifest.permission.CAMERA);
        activity.takePhoto();
        assertArrayEquals(new String[] {Manifest.permission.CAMERA},
                Shadows.shadowOf(activity).getLastRequestedPermission().requestedPermissions);
    }
}
