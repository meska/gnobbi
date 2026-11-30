package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.Manifest;
import android.os.Looper;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowActivity;

/** The gallery's media permission is asked the first time the attach popup opens and never again, whatever the answer. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class GalleryPermissionTest {
    private final MainActivity activity = Robolectric.buildActivity(MainActivity.class).get(); // get(), not create(): onCreate loads the native engine
    private final ShadowActivity shadow = Shadows.shadowOf(activity);

    private static void idle() { Shadows.shadowOf(Looper.getMainLooper()).idle(); }

    @Test public void askedOnTheFirstOpeningOnly() {
        Shadows.shadowOf(activity.getApplication()).denyPermissions(Gallery.permissions(35));
        activity.loadGallery(60);
        idle();
        ShadowActivity.PermissionsRequest first = shadow.getLastRequestedPermission();
        assertNotNull(first);
        assertArrayEquals(Gallery.permissions(35), first.requestedPermissions);
        activity.loadGallery(60);
        activity.loadGallery(60);
        idle();
        assertSame("asked again", first, shadow.getLastRequestedPermission()); // each request is a new object
    }
}
