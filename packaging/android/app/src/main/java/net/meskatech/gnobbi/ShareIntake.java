package net.meskatech.gnobbi;

import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ProviderInfo;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.provider.OpenableColumns;
import android.util.Log;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.Locale;

/** An incoming SEND / SEND_MULTIPLE: the files are copied into the app cache (the engine reads paths, not content:// URIs) and handed to the engine. */
final class ShareIntake {
    private ShareIntake() {}

    /** A file bigger than this is not copied: the engine's upload limit (50 MB by default) is far below it. */
    static final long MAX_COPY = 256L << 20;

    /** At most this many files and bytes per share, as on iOS (10 items); a sender can attach hundreds and the copies fill the cache. */
    static final int MAX_URIS = 10;
    static final long MAX_TOTAL = 512L << 20;

    static boolean isShare(Intent intent) {
        String a = intent == null ? null : intent.getAction();
        return Intent.ACTION_SEND.equals(a) || Intent.ACTION_SEND_MULTIPLE.equals(a);
    }

    static File root(Context ctx) {
        return new File(ctx.getCacheDir(), "share");
    }

    /** Reads the intent now (on the UI thread) and copies the files on a worker: a video can be large. The activity must stay alive until the engine has the share (it holds the read grants). */
    static void deliver(Context ctx, Intent intent) {
        final String shortcut = intent.getStringExtra(Intent.EXTRA_SHORTCUT_ID);
        final CharSequence text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT);
        final String type = intent.getType();
        final ArrayList<Uri> uris = streams(ctx, intent);
        final Context app = ctx.getApplicationContext();
        new Thread(() -> {
            purgeOld(root(app));
            File dir = new File(root(app), Long.toString(System.nanoTime()));
            Native.shareBegin(text == null ? null : text.toString(), shortcut);
            int n = 0;
            long left = MAX_TOTAL;
            for (Uri uri : uris) {
                try {
                    String name = name(app, uri);
                    File out = new File(dir, n + "_" + name);
                    left -= copy(app, uri, dir, out, Math.min(MAX_COPY, left));
                    String mime = app.getContentResolver().getType(uri);
                    if (mime == null || mime.equals("*/*")) mime = type == null || type.equals("*/*") ? null : type;
                    Native.shareFile(out.getAbsolutePath(), mime, name);
                    n++;
                } catch (IOException | RuntimeException e) {
                    Log.w("Gnobbi", "shared file not copied: " + e.getClass().getSimpleName()); // class only: the name is the user's
                }
            }
            Native.shareEnd();
        }, "gnobbi-share").start();
    }

    /** Only content:// URIs the sender granted us: a file:// one would name our own private files (the activity is exported), and so would one of our own providers (the app reads them without a grant). */
    @SuppressWarnings("deprecation")
    static ArrayList<Uri> streams(Context ctx, Intent intent) {
        LinkedHashSet<Uri> found = new LinkedHashSet<>();
        try {
            if (Build.VERSION.SDK_INT >= 33) {
                Uri one = intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri.class);
                if (one != null) found.add(one);
                ArrayList<Uri> many = intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri.class);
                if (many != null) found.addAll(many);
            } else {
                Object one = intent.getParcelableExtra(Intent.EXTRA_STREAM);
                if (one instanceof Uri) found.add((Uri) one);
                ArrayList<Uri> many = intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
                if (many != null) found.addAll(many);
            }
        } catch (RuntimeException e) {
            Log.w("Gnobbi", "share extras unreadable: " + e.getClass().getSimpleName());
        }
        ClipData clip = intent.getClipData(); // some apps fill only this
        if (found.isEmpty() && clip != null) {
            for (int i = 0; i < clip.getItemCount(); i++) if (clip.getItemAt(i).getUri() != null) found.add(clip.getItemAt(i).getUri());
        }
        ArrayList<Uri> out = new ArrayList<>();
        for (Uri u : found) {
            if (out.size() >= MAX_URIS) break;
            if (u != null && "content".equals(u.getScheme()) && !ours(ctx, u)) out.add(u);
        }
        return out;
    }

    /** No authority, an odd one (user id, port, trailing dot: the system may still map it to our provider), or an authority of a provider of this package. */
    static boolean ours(Context ctx, Uri u) {
        String authority = u.getAuthority();
        if (authority == null || authority.isEmpty() || authority.contains("@") || authority.contains(":") || authority.endsWith(".")) return true;
        authority = authority.toLowerCase(Locale.ROOT);
        ProviderInfo p = ctx.getPackageManager().resolveContentProvider(authority, 0);
        return p != null && ctx.getPackageName().equals(p.packageName);
    }

    /** The name the sender gives the file, as a plain file name. */
    static String name(Context ctx, Uri uri) {
        String name = null;
        try (Cursor c = ctx.getContentResolver().query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst()) name = c.getString(0);
        } catch (RuntimeException e) {
            // no name: the last path segment below
        }
        if (name == null || name.trim().isEmpty()) name = uri.getLastPathSegment();
        return clean(name);
    }

    static String clean(String name) {
        if (name == null) return "file";
        String n = name.replace('\\', '/');
        n = n.substring(n.lastIndexOf('/') + 1).trim();
        return n.isEmpty() || n.equals(".") || n.equals("..") ? "file" : n;
    }

    /** Returns the bytes copied; more than `limit` fails. */
    static long copy(Context ctx, Uri uri, File dir, File out, long limit) throws IOException {
        if (!dir.isDirectory() && !dir.mkdirs()) throw new IOException("no cache dir");
        long total = 0;
        try (InputStream in = ctx.getContentResolver().openInputStream(uri)) {
            if (in == null) throw new IOException("no stream");
            try (OutputStream o = new FileOutputStream(out)) {
                byte[] buf = new byte[64 * 1024];
                for (int r; (r = in.read(buf)) > 0; ) {
                    total += r;
                    if (total > limit) throw new IOException("too big");
                    o.write(buf, 0, r);
                }
            }
            return total;
        } catch (IOException | RuntimeException e) {
            out.delete();
            throw e instanceof IOException ? (IOException) e : new IOException(e);
        }
    }

    /** Copies left by a share that ended with Back (no finishShare) go after an hour. */
    private static void purgeOld(File root) {
        File[] old = root.listFiles();
        if (old == null) return;
        for (File f : old) if (System.currentTimeMillis() - f.lastModified() > 3600_000L) delete(f);
    }

    /** The share is over: the copies go. */
    static void clear(Context ctx) {
        delete(root(ctx));
    }

    private static void delete(File f) {
        File[] kids = f.listFiles();
        if (kids != null) for (File k : kids) delete(k);
        f.delete();
    }
}
