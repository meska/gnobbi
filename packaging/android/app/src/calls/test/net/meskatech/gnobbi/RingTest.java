package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.app.Notification;
import android.content.Context;
import android.content.Intent;
import androidx.test.core.app.ApplicationProvider;
import java.util.HashMap;
import java.util.Map;
import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class RingTest {
    private final Context ctx = ApplicationProvider.getApplicationContext();

    @After public void reset() {
        RingService.ringing = null;
        MainActivity.resumed = false;
    }

    private static PushPayload push() {
        Map<String, String> data = new HashMap<>();
        data.put("gnobbi_account", "3:7:accounts/3");
        data.put("room_id", "!r:x");
        data.put("event_id", "$e");
        return PushPayload.parse(data);
    }

    @Test public void onlyARingRings() {
        for (String alert : new String[] {"", "S", "OAnn", "TAnn\nhi", "R\nAnn", "Rx\nAnn"}) {
            assertFalse(alert, Calls.ring(ctx, push(), alert));
        }
        assertNull(Shadows.shadowOf((android.app.Application) ctx).getNextStartedService());
        assertTrue(Calls.ring(ctx, push(), "R20000\nAnn"));
        Intent started = Shadows.shadowOf((android.app.Application) ctx).getNextStartedService();
        assertEquals(RingService.class.getName(), started.getComponent().getClassName());
        assertEquals(20000, started.getLongExtra("left", 0));
    }

    /** The engine runs one call: a second one must not ring with an «Answer» that does nothing. */
    @Test public void duringACallAnotherOneDoesNotRing() {
        CallService.running = true;
        try {
            assertFalse(Calls.ring(ctx, push(), "R20000\nAnn"));
        } finally {
            CallService.running = false;
        }
    }

    @Test public void theAppOnScreenShowsItsOwnCard() {
        MainActivity.resumed = true;
        assertTrue(Calls.ring(ctx, push(), "R20000\nAnn"));
        assertNull(Shadows.shadowOf((android.app.Application) ctx).getNextStartedService());
    }

    @Test public void fullScreenOnlyWithThePermission() {
        RingService.channel(ctx);
        RingService.Ring ring = new RingService.Ring(push(), "Ann");
        Notification headsUp = RingService.notification(ctx, ring, false);
        assertNull(headsUp.fullScreenIntent);
        assertEquals(2, headsUp.actions.length); // decline and answer stay
        assertTrue((headsUp.flags & Notification.FLAG_INSISTENT) != 0);
        assertNotNull(RingService.notification(ctx, ring, true).fullScreenIntent);
    }

    @Test public void answerFromTheNotificationReachesTheRingingCall() {
        RingService.ringing = new RingService.Ring(push(), "Ann");
        MainActivity.deliverTap(RingService.answerIntent(ctx, push()));
        assertNull(RingService.ringing);
    }

    /** MainActivity is exported: extras from another app must not answer (and open the microphone). */
    @Test public void onlyTheRingingCallIsAnswered() {
        assertFalse(Calls.answer(RingService.answerIntent(ctx, push())));
        RingService.ringing = new RingService.Ring(push(), "Ann");
        assertFalse(Calls.answer(RingService.answerIntent(ctx, push()).putExtra(Notifier.EXTRA_EVENT, "$other")));
        assertFalse(RingService.take("3:7:accounts/3", "!r:x", null));
        assertTrue(RingService.take("3:7:accounts/3", "!r:x", "$e"));
        assertNull(RingService.ringing);
    }
}
