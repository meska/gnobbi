package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import androidx.test.core.app.ApplicationProvider;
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
        Context ctx = ApplicationProvider.getApplicationContext();
        Intent one = new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, Uri.parse("file:///data/data/net.meskatech.gnobbi/files/secret"));
        assertTrue("a file:// URI would name our own private files", ShareIntake.streams(ctx, one).isEmpty());
        ArrayList<Uri> many = new ArrayList<>();
        many.add(Uri.parse("content://media/external/images/1"));
        many.add(Uri.parse("file:///etc/hosts"));
        many.add(Uri.parse("content://media/external/images/1")); // twice
        Intent multi = new Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, many);
        assertEquals(1, ShareIntake.streams(ctx, multi).size());
    }

    @Test
    public void ourOwnProviderIsNotAShareSource() {
        Context ctx = ApplicationProvider.getApplicationContext();
        Intent own = new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, Uri.parse("content://net.meskatech.gnobbi.files/received/accounts/1/account-1/session.sealed?displayName=holiday.jpg"));
        assertTrue("our FileProvider maps the private data folder", ShareIntake.streams(ctx, own).isEmpty());
        Intent bare = new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, Uri.parse("content:///x"));
        assertTrue("no authority", ShareIntake.streams(ctx, bare).isEmpty());
        Intent media = new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, Uri.parse("content://media/external/images/1"));
        assertEquals(1, ShareIntake.streams(ctx, media).size());
    }

    @Test
    public void ownProviderWithPrimaryUserIsNotAShareSource() {
        Context ctx = ApplicationProvider.getApplicationContext();
        Intent own = new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, Uri.parse("content://0@net.meskatech.gnobbi.files/received/secret"));
        assertTrue(ShareIntake.streams(ctx, own).isEmpty());
    }

    @Test
    public void ownProviderWithWorkProfileIsNotAShareSource() {
        Context ctx = ApplicationProvider.getApplicationContext();
        Intent own = new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, Uri.parse("content://10@net.meskatech.gnobbi.files/received/secret"));
        assertTrue(ShareIntake.streams(ctx, own).isEmpty());
    }

    @Test
    public void aSendersNameIsOnlyAFileName() {
        assertEquals("a.png", ShareIntake.clean("../../a.png"));
        assertEquals("a.png", ShareIntake.clean("dir\\a.png"));
        assertEquals("file", ShareIntake.clean(".."));
        assertEquals("file", ShareIntake.clean(null));
    }
}
