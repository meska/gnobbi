package net.meskatech.gnobbi;

import static android.media.AudioDeviceInfo.*;
import static org.junit.Assert.assertEquals;

import org.junit.Test;

public class CallServiceTest {
    @Test
    public void aHeadsetElseTheEarpieceAndTheLoudspeakerOnlyWhenAsked() {
        assertEquals(TYPE_BUILTIN_EARPIECE, CallService.pick(new int[] {TYPE_BUILTIN_EARPIECE, TYPE_BUILTIN_SPEAKER}, false));
        assertEquals(TYPE_WIRED_HEADSET, CallService.pick(new int[] {TYPE_BUILTIN_SPEAKER, TYPE_WIRED_HEADSET}, false));
        assertEquals(TYPE_BLUETOOTH_SCO, CallService.pick(new int[] {TYPE_WIRED_HEADSET, TYPE_BLUETOOTH_SCO}, false));
        assertEquals(TYPE_BUILTIN_SPEAKER, CallService.pick(new int[] {TYPE_BUILTIN_EARPIECE, TYPE_BLUETOOTH_SCO}, true));
    }
}
