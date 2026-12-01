package net.meskatech.gnobbi;

import android.app.Activity;
import android.content.Context;
import android.content.pm.PackageManager;
import java.util.List;
import kotlin.Unit;
import org.unifiedpush.android.connector.UnifiedPush;

/** Direct build: FCM or UnifiedPush (connector 3.x, system distributor chooser of the library, no UI of ours besides the Settings row). */
final class PushProvider {
    private PushProvider() {}

    enum Start { FCM, REGISTER, PICK_DEFAULT }

    /** Pure: a distributor that acknowledged and is still installed keeps UnifiedPush; without Google Play services any distributor is used. */
    static Start decide(boolean ackInstalled, boolean gms, boolean anyDistributor) {
        if (ackInstalled) return Start.REGISTER;
        if (!gms && anyDistributor) return Start.PICK_DEFAULT;
        return Start.FCM;
    }

    /** Google Play services installed and enabled. GoogleApiAvailability is not on the compile classpath (firebase-messaging hides it): no new dependency for this. */
    static boolean gms(Context ctx) {
        try {
            return ctx.getPackageManager().getApplicationInfo("com.google.android.gms", 0).enabled;
        } catch (PackageManager.NameNotFoundException e) {
            return false;
        }
    }

    private static void register(Context ctx) {
        UnifiedPush.register(ctx, "default", null, null);
    }

    /** True when UnifiedPush took over the registration; false: the caller fetches the FCM token. */
    static boolean start(Activity activity) {
        List<String> distributors = UnifiedPush.getDistributors(activity);
        String ack = UnifiedPush.getAckDistributor(activity);
        switch (decide(ack != null && distributors.contains(ack), gms(activity), !distributors.isEmpty())) {
            case REGISTER:
                register(activity);
                return true;
            case PICK_DEFAULT:
                UnifiedPush.tryUseCurrentOrDefaultDistributor(activity, ok -> {
                    if (ok) register(activity);
                    return Unit.INSTANCE;
                });
                return true;
            default:
                return false;
        }
    }

    /** Pure: a saved distributor that is still installed is the user's choice (Google clears it). */
    static boolean chosen(String saved, List<String> distributors) {
        return saved != null && distributors.contains(saved);
    }

    static boolean unifiedPushChosen(Context ctx) {
        return chosen(UnifiedPush.getSavedDistributor(ctx), UnifiedPush.getDistributors(ctx));
    }

    /**
     * The Push row as Rust reads it (push.rs parse_providers): "id\tlabel" lines, the chosen one prefixed with "*";
     * Google (empty id) only with Google Play services. Empty when no distributor is installed.
     */
    static String providers(Context ctx) {
        List<String> distributors = UnifiedPush.getDistributors(ctx);
        if (distributors.isEmpty()) return "";
        String saved = UnifiedPush.getSavedDistributor(ctx);
        PackageManager pm = ctx.getPackageManager();
        StringBuilder out = new StringBuilder();
        if (gms(ctx)) out.append(chosen(saved, distributors) ? "" : "*").append("\tGoogle\n");
        for (String id : distributors) {
            String label = id;
            try {
                label = pm.getApplicationLabel(pm.getApplicationInfo(id, 0)).toString();
            } catch (PackageManager.NameNotFoundException e) {
                // keeps the package name
            }
            out.append(id.equals(saved) ? "*" : "").append(id).append('\t').append(label.replaceAll("[\\t\\n]", " ")).append('\n');
        }
        return out.toString();
    }

    /** True when a distributor was chosen (UnifiedPush registers); false for Google: the caller fetches the FCM token. */
    static boolean select(Activity activity, String id) {
        if (id.isEmpty()) {
            UnifiedPush.removeDistributor(activity);
            return false;
        }
        UnifiedPush.saveDistributor(activity, id);
        register(activity);
        return true;
    }
}
