package net.meskatech.gnobbi;

import android.app.Activity;
import android.content.Context;

/** Play build: FCM only, no UnifiedPush code or dependency (the direct build has the real one). */
final class PushProvider {
    private PushProvider() {}

    /** True when UnifiedPush took over the registration; false: the caller fetches the FCM token. */
    static boolean start(Activity activity) {
        return false;
    }

    /** Always false: no UnifiedPush here. */
    static boolean unifiedPushChosen(Context ctx) {
        return false;
    }

    /** No lines: no Push row. */
    static String providers(Context ctx) {
        return "";
    }

    static boolean select(Activity activity, String id) {
        return false;
    }
}
