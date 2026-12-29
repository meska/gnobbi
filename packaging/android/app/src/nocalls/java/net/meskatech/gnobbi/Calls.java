package net.meskatech.gnobbi;

import android.content.Context;
import android.content.Intent;

/** Voice calls are not in this package: see src/calls (app/build.gradle.kts). */
final class Calls {
    private Calls() {}

    static boolean ring(Context ctx, PushPayload p, String alert) {
        return false;
    }

    static boolean answer(Intent intent) {
        return false;
    }

    static void cameraPermission(android.content.Context ctx, boolean granted) {}
}
