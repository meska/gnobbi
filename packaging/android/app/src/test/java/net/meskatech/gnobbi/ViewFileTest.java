package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.content.Context;
import android.content.Intent;
import androidx.test.core.app.ApplicationProvider;
import java.io.File;
import java.nio.file.Files;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class ViewFileTest {
    private final Context ctx = ApplicationProvider.getApplicationContext();

    /** FileProvider caches its roots per authority for the whole JVM; every test has its own files dir. */
    @Before public void forgetProviderRoots() throws Exception {
        java.lang.reflect.Field cache = androidx.core.content.FileProvider.class.getDeclaredField("sCache");
        cache.setAccessible(true);
        ((java.util.HashMap<?, ?>) cache.get(null)).clear();
    }

    private File file(String folder) throws Exception {
        return file(folder, "4321-0.pdf");
    }

    private File file(String folder, String leaf) throws Exception {
        File dir = new File(ctx.getFilesDir(), ".local/share/gnobbi/acct/" + folder);
        assertTrue(dir.mkdirs() || dir.isDirectory());
        File f = new File(dir, leaf);
        Files.write(f.toPath(), new byte[] {1, 2, 3});
        return f;
    }

    private Intent started() {
        return Shadows.shadowOf((android.app.Application) ctx).getNextStartedActivity();
    }

    private void opens(String name, String mime) throws Exception {
        assertTrue(name, MainActivity.view(ctx, file("video-tmp").getPath(), name));
        Intent view = started();
        assertEquals(name, Intent.ACTION_VIEW, view.getAction());
        assertEquals(name, mime, view.getType());
        assertTrue(name, (view.getFlags() & Intent.FLAG_GRANT_READ_URI_PERMISSION) != 0);
        assertEquals("net.meskatech.gnobbi.files", view.getData().getAuthority());
    }

    @Test public void namesWithSpacesAccentsAndSymbolsOpenWithTheirOwnType() throws Exception {
        opens("relazione.pdf", "application/pdf");
        opens("relazione trimestrale.pdf", "application/pdf");
        opens("città.PDF", "application/pdf");
        opens("Documento 1.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document");
        opens("a+b [1].pdf", "application/pdf");
    }

    @Test public void anythingOutsideTheTempFolderIsRefused() throws Exception {
        assertFalse(MainActivity.view(ctx, file("store").getPath(), "store.pdf"));
        assertFalse(MainActivity.view(ctx, file("video-tmp").getPath() + "/../../store/4321-0.pdf", "x.pdf"));
        assertNull(started());
    }

    @Test public void aTypeWithoutMimeIsRefusedWithNoChooser() throws Exception {
        for (String name : new String[] {"senza-estensione", "a.zzzunknown", "finisce.", "con spazio"}) {
            assertFalse(name, MainActivity.view(ctx, file("video-tmp", "4321-0.zzzunknown").getPath(), name));
        }
        assertNull(started());
    }

    @Test public void aNameWithoutExtensionOpensWithTheFilesType() throws Exception {
        for (String name : new String[] {"video", "Video", "una didascalia"}) {
            assertTrue(name, MainActivity.view(ctx, file("video-tmp", "4321-0.mp4").getPath(), name));
            assertEquals(name, "video/mp4", started().getType());
        }
    }
}
