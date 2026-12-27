package net.meskatech.gnobbi;

import static org.junit.Assert.assertEquals;

import android.app.Activity;
import android.view.Window;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

/** The viewer colours the system bars while open and gives back exactly what was there. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class ViewerBarsTest {
    @Test public void theViewerColourIsAppliedAndThenRestored() {
        Window w = Robolectric.buildActivity(Activity.class).create().get().getWindow();
        w.setStatusBarColor(0xff000001);
        w.setNavigationBarColor(0xff000002);
        w.setNavigationBarContrastEnforced(true);
        MainActivity.viewerBars(w, 0xff111a15);
        MainActivity.viewerBars(w, 0xfff0f0f0); // the theme changed while it was open
        assertEquals(0xfff0f0f0, w.getStatusBarColor());
        assertEquals(0xfff0f0f0, w.getNavigationBarColor());
        assertEquals(false, w.isNavigationBarContrastEnforced());
        MainActivity.viewerBars(w, 0);
        assertEquals(0xff000001, w.getStatusBarColor());
        assertEquals(0xff000002, w.getNavigationBarColor());
        assertEquals(true, w.isNavigationBarContrastEnforced());
    }
}
