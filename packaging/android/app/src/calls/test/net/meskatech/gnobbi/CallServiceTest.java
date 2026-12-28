package net.meskatech.gnobbi;

import static android.media.AudioDeviceInfo.*;
import static org.junit.Assert.assertEquals;

import org.junit.Test;

public class CallServiceTest {
    @Test
    public void aHeadsetWinsOverTheLoudspeakerAndTheEarpieceIsNeverChosen() {
        assertEquals(TYPE_BUILTIN_SPEAKER, CallService.pick(new int[] {TYPE_BUILTIN_EARPIECE, TYPE_BUILTIN_SPEAKER}));
        assertEquals(TYPE_WIRED_HEADSET, CallService.pick(new int[] {TYPE_BUILTIN_SPEAKER, TYPE_WIRED_HEADSET}));
        assertEquals(TYPE_BLUETOOTH_SCO, CallService.pick(new int[] {TYPE_WIRED_HEADSET, TYPE_BLUETOOTH_SCO}));
    }
}
