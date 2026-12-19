package net.meskatech.gnobbi;

import android.graphics.Bitmap;
import android.media.MediaDataSource;
import android.media.MediaMetadataRetriever;
import java.nio.ByteBuffer;

/**
 * Called by the engine over JNI: still frames of a video held in memory, as RGBA. No file and no storage permission;
 * every failure (a clip the system cannot parse included) is a null, never an exception into native code.
 */
public final class VideoFrames {
    /** The bytes of a clip as a {@link MediaDataSource}. */
    static final class Bytes extends MediaDataSource {
        private final byte[] data;

        Bytes(byte[] data) {
            this.data = data;
        }

        @Override public int readAt(long position, byte[] buffer, int offset, int size) {
            if (position >= data.length) return -1;
            int n = (int) Math.min(size, data.length - position);
            System.arraycopy(data, (int) position, buffer, offset, n);
            return n;
        }

        @Override public long getSize() {
            return data.length;
        }

        @Override public void close() {}
    }

    private final MediaMetadataRetriever retriever = new MediaMetadataRetriever();
    private int width;
    private int height;

    VideoFrames(MediaDataSource source) {
        retriever.setDataSource(source);
    }

    /** null when the system cannot read the clip. */
    public static VideoFrames open(byte[] video) {
        try {
            return new VideoFrames(new Bytes(video));
        } catch (RuntimeException e) {
            return null;
        }
    }

    /** The frame at `us` microseconds as width*height*4 RGBA bytes (see width/height), null when there is none. */
    public byte[] at(long us) {
        try {
            Bitmap frame = retriever.getFrameAtTime(us, MediaMetadataRetriever.OPTION_CLOSEST);
            if (frame == null) return null;
            // API 26-27 may hand back RGB_565.
            Bitmap rgba = frame.getConfig() == Bitmap.Config.ARGB_8888 ? frame : frame.copy(Bitmap.Config.ARGB_8888, false);
            if (rgba == null) return null;
            // shortcut: the clip is copied into a byte[] and the frame is at full size; use a direct buffer if a big clip runs out of memory.
            byte[] out = new byte[rgba.getWidth() * rgba.getHeight() * 4];
            rgba.copyPixelsToBuffer(ByteBuffer.wrap(out));
            width = rgba.getWidth();
            height = rgba.getHeight();
            if (rgba != frame) rgba.recycle();
            frame.recycle();
            return out;
        } catch (RuntimeException e) {
            return null;
        }
    }

    public int width() {
        return width;
    }

    public int height() {
        return height;
    }

    public void close() {
        try {
            retriever.release();
        } catch (RuntimeException | java.io.IOException e) {
            // nothing left to free
        }
    }
}
