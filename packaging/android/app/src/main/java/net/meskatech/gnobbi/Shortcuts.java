package net.meskatech.gnobbi;

import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Paint;
import androidx.core.content.pm.ShortcutInfoCompat;
import androidx.core.content.pm.ShortcutManagerCompat;
import androidx.core.graphics.drawable.IconCompat;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** Direct Share: the newest chats as tiles of the system share menu (share-target in res/xml/shortcuts.xml). The id is what the engine gave: `<user id>\t<room id>`. */
final class Shortcuts {
    static final String CATEGORY = "net.meskatech.gnobbi.category.SHARE_TARGET";
    private final ArrayList<ShortcutInfoCompat> next = new ArrayList<>();

    /** Queues a tile; without a picture the initials go on a circle of `color` (0xRRGGBB). */
    void add(Context ctx, String id, String label, int color, String initials, byte[] png) {
        Bitmap bmp = png == null ? null : BitmapFactory.decodeByteArray(png, 0, png.length);
        if (bmp == null) bmp = initials(color, initials);
        next.add(new ShortcutInfoCompat.Builder(ctx, id)
            .setShortLabel(label.isEmpty() ? "?" : label)
            .setIcon(IconCompat.createWithBitmap(bmp))
            .setIntent(new Intent(ctx, MainActivity.class).setAction(Intent.ACTION_MAIN))
            .setLongLived(true)
            .setCategories(Collections.singleton(CATEGORY))
            .build());
    }

    /** The queued tiles replace the published ones. */
    void commit(Context ctx) {
        List<ShortcutInfoCompat> tiles = new ArrayList<>(next);
        next.clear();
        int max = ShortcutManagerCompat.getMaxShortcutCountPerActivity(ctx);
        if (tiles.size() > max) tiles = tiles.subList(0, max);
        // Long-lived tiles can stay in the system's cache after they leave the dynamic set, so after sign-out the chat names could still be offered.
        // Hypothesis, not proven: needs a device to confirm that the cache really kept them.
        ArrayList<String> gone = new ArrayList<>();
        for (ShortcutInfoCompat old : ShortcutManagerCompat.getDynamicShortcuts(ctx)) gone.add(old.getId());
        for (ShortcutInfoCompat t : tiles) gone.remove(t.getId());
        if (!gone.isEmpty()) ShortcutManagerCompat.removeLongLivedShortcuts(ctx, gone);
        ShortcutManagerCompat.setDynamicShortcuts(ctx, tiles);
    }

    private static Bitmap initials(int color, String text) {
        int size = 192;
        Bitmap b = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888);
        Canvas c = new Canvas(b);
        Paint p = new Paint(Paint.ANTI_ALIAS_FLAG);
        p.setColor(0xFF000000 | color);
        c.drawCircle(size / 2f, size / 2f, size / 2f, p);
        p.setColor(0xFFFFFFFF);
        p.setTextSize(size * 0.42f);
        p.setTextAlign(Paint.Align.CENTER);
        c.drawText(text, size / 2f, size / 2f - (p.descent() + p.ascent()) / 2f, p);
        return b;
    }
}
