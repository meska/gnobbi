package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.content.Context;
import androidx.test.core.app.ApplicationProvider;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class CopySecretTest {
    private final Context ctx = ApplicationProvider.getApplicationContext();

    @Test public void clipboardHoldsExactlyTheKeyAndIsSensitive() {
        String key = "EsTu abcd 1234 WXYZ";
        assertTrue(MainActivity.copySecret(ctx, key));
        ClipData clip = ((ClipboardManager) ctx.getSystemService(Context.CLIPBOARD_SERVICE)).getPrimaryClip();
        assertEquals(key, clip.getItemAt(0).getText().toString());
        assertTrue(clip.getDescription().getExtras().getBoolean(ClipDescription.EXTRA_IS_SENSITIVE));
    }

    @Test public void plainCopyIsNotSensitive() {
        assertTrue(MainActivity.copy(ctx, "https://matrix.to/#/@a:b.org", false));
        ClipData clip = ((ClipboardManager) ctx.getSystemService(Context.CLIPBOARD_SERVICE)).getPrimaryClip();
        assertEquals("https://matrix.to/#/@a:b.org", clip.getItemAt(0).getText().toString());
        assertNull(clip.getDescription().getExtras());
    }
}
