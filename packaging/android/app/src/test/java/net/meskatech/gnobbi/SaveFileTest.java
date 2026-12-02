package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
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

    // A real descriptor transfer (detachFd) needs Android internals not implemented in Robolectric.
    @Test public void unopenableDocumentIsDeliveredAsAFailure() {
        Intent document = new Intent().setData(Uri.parse("content://no.such.provider/x"));
        assertArrayEquals(new String[] {MainActivity.UNOPENED}, MainActivity.saveResult(ctx.getContentResolver(), Activity.RESULT_OK, document));
    }

    @Test public void cancelledSaveDoesNotDeliverAPath() {
        assertArrayEquals(new String[0], MainActivity.saveResult(ctx.getContentResolver(), Activity.RESULT_CANCELED, null));
    }
}
