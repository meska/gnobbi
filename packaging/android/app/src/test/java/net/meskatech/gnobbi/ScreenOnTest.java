package net.meskatech.gnobbi;

import static org.junit.Assert.assertEquals;

import android.app.Activity;
import android.view.Window;
import android.view.WindowManager.LayoutParams;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class ScreenOnTest {
    private static int flag(Window w) {
        return w.getAttributes().flags & LayoutParams.FLAG_KEEP_SCREEN_ON;
    }

    @Test public void theScreenStaysOnOnlyWhileWantedAndResumed() {
        Window w = Robolectric.buildActivity(Activity.class).create().get().getWindow();
        MainActivity.ScreenOn screen = new MainActivity.ScreenOn();
        screen.wanted = true;
        screen.apply(w, true);
        assertEquals(LayoutParams.FLAG_KEEP_SCREEN_ON, flag(w));
        screen.apply(w, false); // onPause
        assertEquals(0, flag(w));
        screen.apply(w, true); // onResume, viewer still open
        assertEquals(LayoutParams.FLAG_KEEP_SCREEN_ON, flag(w));
        screen.wanted = false;
        screen.apply(w, true);
        assertEquals(0, flag(w));
    }
}
