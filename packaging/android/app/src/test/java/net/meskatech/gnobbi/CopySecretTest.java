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
        assertTrue(MainActivity.copySecret(ctx, key, 0));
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

    private ClipboardManager board() { return (ClipboardManager) ctx.getSystemService(Context.CLIPBOARD_SERVICE); }

    @Test public void wipeClearsOurClip() {
        assertTrue(MainActivity.copySecret(ctx, "EsTu abcd 1234 WXYZ", 0));
        MainActivity.wipeIfDue(ctx);
        assertTrue(board().getPrimaryClip() == null || board().getPrimaryClip().getItemCount() == 0);
    }

    // The clipboard is readable only with window focus: the wipe waiting for the user's return must run from the focus hook, and only when gained.
    @Test public void wipeRunsWhenTheWindowGainsFocusNotBefore() {
        assertTrue(MainActivity.copySecret(ctx, "EsTu abcd 1234 WXYZ", 0));
        MainActivity.focusChanged(ctx, false);
        assertEquals("EsTu abcd 1234 WXYZ", board().getPrimaryClip().getItemAt(0).getText().toString());
        MainActivity.focusChanged(ctx, true);
        assertTrue(board().getPrimaryClip() == null || board().getPrimaryClip().getItemCount() == 0);
    }

    @Test public void wipeLeavesWhatTheUserCopiedAfterwards() {
        assertTrue(MainActivity.copySecret(ctx, "EsTu abcd 1234 WXYZ", 0));
        assertTrue(MainActivity.copy(ctx, "other", false));
        MainActivity.wipeIfDue(ctx);
        assertEquals("other", board().getPrimaryClip().getItemAt(0).getText().toString());
    }
}
