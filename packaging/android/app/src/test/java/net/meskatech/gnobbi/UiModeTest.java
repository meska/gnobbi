package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.content.res.Configuration;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLog;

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

    private static long delivered() {
        return ShadowLog.getLogs().stream().filter(l -> l.msg.contains("ui mode not delivered to the engine")).count();
    }

    /** The real Activity hands the mode to the engine on resume and on configuration change (no library in unit tests: the fallback line is the trace). */
    @Test @Config(sdk = 35, qualifiers = "night")
    public void activityDeliversOnResumeAndConfigurationChange() {
        ShadowLog.clear();
        // Lifecycle methods called directly: create() would run NativeActivity.onCreate, which Robolectric cannot host.
        MainActivity a = Robolectric.buildActivity(MainActivity.class).get();
        a.onResume();
        assertEquals(1, delivered());
        a.onConfigurationChanged(new Configuration(a.getResources().getConfiguration()));
        assertEquals(2, delivered());
    }
}
