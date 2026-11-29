package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.content.res.Configuration;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

/** The phone's dark mode reaches the engine as the raw Configuration.uiMode. */
@RunWith(RobolectricTestRunner.class)
public class UiModeTest {
    private static int night(int uiMode) { return uiMode & Configuration.UI_MODE_NIGHT_MASK; }

    private static int read() {
        return Native.uiMode(Robolectric.buildActivity(MainActivity.class).get());
    }

    @Test @Config(sdk = 35, qualifiers = "night")
    public void nightIsRead() { assertEquals(Configuration.UI_MODE_NIGHT_YES, night(read())); }

    @Test @Config(sdk = 35, qualifiers = "notnight")
    public void dayIsRead() { assertEquals(Configuration.UI_MODE_NIGHT_NO, night(read())); }
}
