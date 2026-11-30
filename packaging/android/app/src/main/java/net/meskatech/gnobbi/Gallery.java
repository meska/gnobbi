package net.meskatech.gnobbi;

import android.Manifest;
import android.content.ContentResolver;
import android.content.ContentUris;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.MediaStore;
import android.util.Log;
import android.util.Size;
import java.io.ByteArrayOutputStream;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/** The recent pictures and videos of MediaStore for the attach popup's grid: ids and JPEG thumbnails go to the engine, never to disk. */
final class Gallery {
    private Gallery() {}

    private static final int THUMB = 256;
    /** The items whose thumbnail the engine already holds (it keeps those still in the list), so an opening does not ask for them again. */
    private static final Set<String> SENT = new HashSet<>();

    /** What to ask for, by Android version: only the permissions that version knows. */
    static String[] permissions(int sdk) {
        if (sdk >= 34) return new String[] {Manifest.permission.READ_MEDIA_IMAGES, Manifest.permission.READ_MEDIA_VIDEO, "android.permission.READ_MEDIA_VISUAL_USER_SELECTED"};
        if (sdk >= 33) return new String[] {Manifest.permission.READ_MEDIA_IMAGES, Manifest.permission.READ_MEDIA_VIDEO};
        return new String[] {Manifest.permission.READ_EXTERNAL_STORAGE};
    }

    /** The newest `max` items, newest first: sends the list (one `video<TAB>uri` per line), then a thumbnail per item. Blocking: call it off the UI thread. */
    static void load(ContentResolver resolver, int max) {
        List<Uri> uris = new ArrayList<>();
        List<Boolean> videos = new ArrayList<>();
        Bundle query = new Bundle();
        query.putStringArray(ContentResolver.QUERY_ARG_SORT_COLUMNS, new String[] {MediaStore.MediaColumns.DATE_ADDED});
        query.putInt(ContentResolver.QUERY_ARG_SORT_DIRECTION, ContentResolver.QUERY_SORT_DIRECTION_DESCENDING);
        query.putInt(ContentResolver.QUERY_ARG_LIMIT, max);
        query.putString(ContentResolver.QUERY_ARG_SQL_SELECTION, MediaStore.Files.FileColumns.MEDIA_TYPE + " IN (" + MediaStore.Files.FileColumns.MEDIA_TYPE_IMAGE + "," + MediaStore.Files.FileColumns.MEDIA_TYPE_VIDEO + ")");
        try (Cursor c = resolver.query(MediaStore.Files.getContentUri("external"), new String[] {MediaStore.Files.FileColumns._ID, MediaStore.Files.FileColumns.MEDIA_TYPE}, query, null)) {
            while (c != null && c.moveToNext() && uris.size() < max) { // the limit is only a hint before Android 11
                boolean video = c.getInt(1) == MediaStore.Files.FileColumns.MEDIA_TYPE_VIDEO;
                uris.add(ContentUris.withAppendedId(video ? MediaStore.Video.Media.EXTERNAL_CONTENT_URI : MediaStore.Images.Media.EXTERNAL_CONTENT_URI, c.getLong(0)));
                videos.add(video);
            }
        } catch (RuntimeException e) { // revoked meanwhile
            Log.w("Gnobbi", "gallery list: " + e.getClass().getSimpleName());
        }
        StringBuilder lines = new StringBuilder();
        for (int i = 0; i < uris.size(); i++) lines.append(videos.get(i) ? '1' : '0').append('\t').append(uris.get(i)).append('\n');
        Native.onGallery(lines.toString());
        Set<String> now = new HashSet<>();
        for (Uri u : uris) now.add(u.toString());
        synchronized (SENT) { SENT.retainAll(now); }
        for (int i = 0; i < uris.size(); i++) {
            synchronized (SENT) { if (SENT.contains(uris.get(i).toString())) continue; }
            byte[] jpeg = thumbnail(resolver, uris.get(i), videos.get(i));
            if (jpeg == null) continue;
            Native.onGalleryThumb(uris.get(i).toString(), jpeg);
            synchronized (SENT) { SENT.add(uris.get(i).toString()); }
        }
    }

    @SuppressWarnings("deprecation") // before Android 10 the old thumbnail calls are the only ones
    private static byte[] thumbnail(ContentResolver resolver, Uri uri, boolean video) {
        try {
            Bitmap bitmap;
            if (Build.VERSION.SDK_INT >= 29) {
                bitmap = resolver.loadThumbnail(uri, new Size(THUMB, THUMB), null);
            } else if (video) {
                bitmap = MediaStore.Video.Thumbnails.getThumbnail(resolver, ContentUris.parseId(uri), MediaStore.Video.Thumbnails.MINI_KIND, null);
            } else {
                bitmap = MediaStore.Images.Thumbnails.getThumbnail(resolver, ContentUris.parseId(uri), MediaStore.Images.Thumbnails.MINI_KIND, null);
            }
            if (bitmap == null) return null;
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            bitmap.compress(Bitmap.CompressFormat.JPEG, 80, out);
            return out.toByteArray();
        } catch (java.io.IOException | RuntimeException e) { // the cell stays a grey square
            Log.w("Gnobbi", "gallery thumbnail: " + e.getClass().getSimpleName());
            return null;
        }
    }
}
