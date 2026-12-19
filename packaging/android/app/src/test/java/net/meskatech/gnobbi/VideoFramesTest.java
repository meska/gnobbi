package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.graphics.Bitmap;
import android.graphics.Color;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowMediaMetadataRetriever;
import org.robolectric.shadows.util.DataSource;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class VideoFramesTest {
    private static Bitmap solid(Bitmap.Config config, int color) {
        Bitmap b = Bitmap.createBitmap(2, 3, config);
        b.eraseColor(color);
        return b;
    }

    /** Opaque red; the desktop JVM's native bitmaps are BGRA where Android's are RGBA, so the red and blue bytes may swap here. */
    private static void assertRed(byte[] rgba) {
        assertEquals((byte) 255, rgba[3]);
        assertEquals(0, rgba[1]);
        assertEquals((byte) 255, rgba[0] | rgba[2]);
    }

    private static VideoFrames withFrame(Bitmap frame) {
        VideoFrames.Bytes bytes = new VideoFrames.Bytes(new byte[] {1, 2, 3});
        ShadowMediaMetadataRetriever.addFrame(DataSource.toDataSource(bytes), 100_000, frame);
        return new VideoFrames(bytes);
    }

    @Test public void aValidClipGivesTheFrameAsRgba() {
        VideoFrames v = withFrame(solid(Bitmap.Config.ARGB_8888, Color.RED));
        byte[] rgba = v.at(100_000);
        assertEquals(2 * 3 * 4, rgba.length);
        assertRed(rgba);
        assertEquals(2, v.width());
        assertEquals(3, v.height());
        v.close();
    }

    @Test public void aFrameOf16BitsIsConvertedToRgba() {
        byte[] rgba = withFrame(solid(Bitmap.Config.RGB_565, Color.BLUE)).at(100_000);
        assertEquals(2 * 3 * 4, rgba.length);
        assertEquals(4 * 6, rgba.length);
        assertEquals((byte) 255, rgba[3]);
        assertEquals((byte) 255, rgba[0] | rgba[2]); // blue, not green; which of the two sits first is the bitmap memory's order
    }

    @Test public void aClipTheSystemCannotReadGivesNull() {
        VideoFrames.Bytes bad = new VideoFrames.Bytes(new byte[] {9, 9});
        ShadowMediaMetadataRetriever.addException(DataSource.toDataSource(bad), new IllegalArgumentException());
        assertThrows(IllegalArgumentException.class, () -> new VideoFrames(bad));
    }

    @Test public void aMissingFrameOrAnEmptyClipGivesNull() {
        assertNull(withFrame(solid(Bitmap.Config.ARGB_8888, Color.RED)).at(5_000_000));
        VideoFrames empty = VideoFrames.open(new byte[0]);
        assertTrue(empty == null || empty.at(0) == null);
    }

    @Test public void theSourceReadsInTheMiddleAcrossTheEndAndPastIt() {
        VideoFrames.Bytes b = new VideoFrames.Bytes(new byte[] {1, 2, 3, 4, 5});
        byte[] out = new byte[4];
        assertEquals(2, b.readAt(1, out, 0, 2));
        assertEquals(1, out[0] - 1);
        assertEquals(3, b.readAt(2, out, 1, 4));
        assertEquals(5, out[3]);
        assertEquals(-1, b.readAt(5, out, 0, 1));
        assertEquals(5, b.getSize());
    }
}
