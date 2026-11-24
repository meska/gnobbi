package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.content.Intent;
import android.net.Uri;
import java.util.ArrayList;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class ShareIntakeTest {
    @Test
    public void onlySendActionsAreShares() {
        assertTrue(ShareIntake.isShare(new Intent(Intent.ACTION_SEND)));
        assertTrue(ShareIntake.isShare(new Intent(Intent.ACTION_SEND_MULTIPLE)));
        assertFalse(ShareIntake.isShare(new Intent(Intent.ACTION_MAIN)));
        assertFalse(ShareIntake.isShare(null));
    }

    @Test
    public void onlyContentUrisAreTaken() {
        Intent one = new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, Uri.parse("file:///data/data/net.meskatech.gnobbi/files/secret"));
        assertTrue("a file:// URI would name our own private files", ShareIntake.streams(one).isEmpty());
        ArrayList<Uri> many = new ArrayList<>();
        many.add(Uri.parse("content://media/external/images/1"));
        many.add(Uri.parse("file:///etc/hosts"));
        many.add(Uri.parse("content://media/external/images/1")); // twice
        Intent multi = new Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, many);
        assertEquals(1, ShareIntake.streams(multi).size());
    }

    @Test
    public void aSendersNameIsOnlyAFileName() {
        assertEquals("a.png", ShareIntake.clean("../../a.png"));
        assertEquals("a.png", ShareIntake.clean("dir\\a.png"));
        assertEquals("file", ShareIntake.clean(".."));
        assertEquals("file", ShareIntake.clean(null));
    }
}
