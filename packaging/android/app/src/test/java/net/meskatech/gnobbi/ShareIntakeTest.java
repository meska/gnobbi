package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import androidx.test.core.app.ApplicationProvider;
import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.IOException;
import java.util.ArrayList;
import org.robolectric.Shadows;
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

    private static int taken(String uri) {
        Context ctx = ApplicationProvider.getApplicationContext();
        return ShareIntake.streams(ctx, new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, Uri.parse(uri))).size();
    }

    @Test
    public void fileUriWithLocalhostAuthorityIsNotTaken() {
        assertEquals(0, taken("file://localhost/data/data/net.meskatech.gnobbi/files/secret"));
    }

    @Test
    public void ourAuthorityInCapitalsIsStillOurs() {
        assertEquals(0, taken("content://NET.Meskatech.Gnobbi.Files/received/secret"));
    }

    @Test
    public void ourAuthorityWithAPortIsStillOurs() {
        assertEquals(0, taken("content://net.meskatech.gnobbi.files:80/received/secret"));
    }

    @Test
    public void ourAuthorityWithATrailingDotIsStillOurs() {
        assertEquals(0, taken("content://net.meskatech.gnobbi.files./received/secret"));
    }

    @Test
    public void moreThanTheLimitOfUrisIsCut() {
        Context ctx = ApplicationProvider.getApplicationContext();
        ArrayList<Uri> many = new ArrayList<>();
        for (int i = 0; i < ShareIntake.MAX_URIS + 5; i++) many.add(Uri.parse("content://media/external/images/" + i));
        Intent multi = new Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, many);
        assertEquals(ShareIntake.MAX_URIS, ShareIntake.streams(ctx, multi).size());
    }

    @Test
    public void aCopyStopsAtTheByteLimit() throws IOException {
        Context ctx = ApplicationProvider.getApplicationContext();
        Uri uri = Uri.parse("content://media/external/files/1");
        Shadows.shadowOf(ctx.getContentResolver()).registerInputStream(uri, new ByteArrayInputStream(new byte[20]));
        File dir = new File(ctx.getCacheDir(), "t");
        File out = new File(dir, "a");
        try {
            ShareIntake.copy(ctx, uri, dir, out, 10);
            fail("20 bytes over a limit of 10");
        } catch (IOException expected) {
            assertFalse("the partial copy is removed", out.exists());
        }
        Shadows.shadowOf(ctx.getContentResolver()).registerInputStream(uri, new ByteArrayInputStream(new byte[20]));
        assertEquals(20, ShareIntake.copy(ctx, uri, dir, out, 20));
    }

    @Test
    public void aSendersNameIsOnlyAFileName() {
        assertEquals("a.png", ShareIntake.clean("../../a.png"));
        assertEquals("a.png", ShareIntake.clean("dir\\a.png"));
        assertEquals("file", ShareIntake.clean(".."));
        assertEquals("file", ShareIntake.clean(null));
    }
}
