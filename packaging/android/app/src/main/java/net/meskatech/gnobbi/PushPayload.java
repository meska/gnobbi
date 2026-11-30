package net.meskatech.gnobbi;

import java.util.HashMap;
import java.util.Map;
import org.json.JSONException;
import org.json.JSONObject;

/** Data fields of a Gnobbi push (event_id_only + gnobbi_account default payload). */
final class PushPayload {
    final String account;
    final String roomId;
    final String eventId; // may be empty: counts-only push

    private PushPayload(String account, String roomId, String eventId) {
        this.account = account;
        this.roomId = roomId;
        this.eventId = eventId;
    }

    /** Null when the push cannot be tied to an account and a room: nothing safe to show or open. */
    static PushPayload parse(Map<String, String> data) {
        if (data == null) return null;
        String account = data.get("gnobbi_account");
        String room = data.get("room_id");
        if (account == null || account.isEmpty() || room == null || room.isEmpty()) return null;
        String event = data.get("event_id");
        return new PushPayload(account, room, event == null ? "" : event);
    }

    /**
     * UnifiedPush delivers the Matrix notify body as is: {"notification":{"room_id","event_id","devices":[{"data":{"default_payload":
     * {"gnobbi_account"}}}]}}. Null when it is not that or cannot be tied to an account and a room.
     */
    static PushPayload parseNotify(String body) {
        try {
            JSONObject n = new JSONObject(body).getJSONObject("notification");
            JSONObject payload = n.getJSONArray("devices").getJSONObject(0).getJSONObject("data").getJSONObject("default_payload");
            Map<String, String> data = new HashMap<>(); // Map.of needs API 30, minSdk is 26
            data.put("gnobbi_account", payload.optString("gnobbi_account", ""));
            data.put("room_id", n.optString("room_id", ""));
            data.put("event_id", n.optString("event_id", ""));
            return parse(data);
        } catch (JSONException | NullPointerException e) {
            return null;
        }
    }
}
