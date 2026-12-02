package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.content.Context;
import android.net.Uri;
import androidx.test.core.app.ApplicationProvider;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class SaveFileTest {
    private final Context ctx = ApplicationProvider.getApplicationContext();

    // The success path (detachFd) needs real Android internals that Robolectric lacks: proved on the emulator with adb pull.
    @Test public void unopenableDocumentGivesNoPath() {
        assertEquals("", MainActivity.openSave(ctx.getContentResolver(), Uri.parse("content://no.such.provider/x")));
    }
}
