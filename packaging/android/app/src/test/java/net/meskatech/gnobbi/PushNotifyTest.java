package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class PushNotifyTest {
    private static final String BODY = "{\"notification\":{\"event_id\":\"$e\",\"room_id\":\"!r:x\",\"type\":\"m.room.message\","
            + "\"devices\":[{\"app_id\":\"net.meskatech.gnobbi.up\",\"pushkey\":\"https://ntfy.example/up\","
            + "\"data\":{\"default_payload\":{\"gnobbi_account\":\"3:7:accounts/3\"}}}]}}";

    @Test public void matrixNotifyBecomesAPayload() {
        PushPayload p = PushPayload.parseNotify(BODY);
        assertEquals("3:7:accounts/3", p.account);
        assertEquals("!r:x", p.roomId);
        assertEquals("$e", p.eventId);
    }

    @Test public void countsOnlyHasNoEvent() {
        assertEquals("", PushPayload.parseNotify(BODY.replace("\"event_id\":\"$e\",", "")).eventId);
    }

    @Test public void anythingElseIsIgnored() {
        assertNull(PushPayload.parseNotify(""));
        assertNull(PushPayload.parseNotify("not json"));
        assertNull(PushPayload.parseNotify("{}"));
        assertNull(PushPayload.parseNotify("{\"notification\":{\"room_id\":\"!r:x\"}}")); // no device: no account
        assertNull(PushPayload.parseNotify(BODY.replace("\"room_id\":\"!r:x\",", ""))); // no room
        assertNull(PushPayload.parseNotify(BODY.replace("gnobbi_account", "other")));
    }
}
