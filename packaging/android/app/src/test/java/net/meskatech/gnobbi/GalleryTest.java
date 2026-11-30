package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import org.junit.Test;

public class GalleryTest {
    @Test
    public void eachAndroidVersionAsksOnlyForItsOwnMediaPermissions() {
        assertArrayEquals(new String[] {"android.permission.READ_EXTERNAL_STORAGE"}, Gallery.permissions(32));
        assertEquals(2, Gallery.permissions(33).length);
        String[] from14 = Gallery.permissions(34);
        assertEquals(3, from14.length);
        assertEquals("android.permission.READ_MEDIA_VISUAL_USER_SELECTED", from14[2]);
    }
}
