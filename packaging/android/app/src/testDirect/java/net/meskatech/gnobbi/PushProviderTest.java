package net.meskatech.gnobbi;

import static net.meskatech.gnobbi.PushProvider.Start.*;
import static org.junit.Assert.assertEquals;

import org.junit.Test;

public class PushProviderTest {
    @Test public void aStillInstalledAcknowledgedDistributorKeepsUnifiedPushEvenWithGoogle() {
        assertEquals(REGISTER, PushProvider.decide(true, true, true));
        assertEquals(REGISTER, PushProvider.decide(true, false, true));
    }

    @Test public void withoutGoogleAnyDistributorIsUsed() {
        assertEquals(PICK_DEFAULT, PushProvider.decide(false, false, true));
    }

    @Test public void withGoogleFcmStaysTheDefault() {
        assertEquals(FCM, PushProvider.decide(false, true, true));
        assertEquals(FCM, PushProvider.decide(false, true, false));
    }

    @Test public void onlyAnInstalledSavedDistributorIsTheChoice() {
        java.util.List<String> installed = java.util.Arrays.asList("a", "b");
        assertEquals(true, PushProvider.chosen("b", installed));
        assertEquals(false, PushProvider.chosen(null, installed));
        assertEquals(false, PushProvider.chosen("gone", installed));
    }

    @Test public void withoutGoogleAndWithoutDistributorThereIsNothingToChange() {
        assertEquals(FCM, PushProvider.decide(false, false, false));
    }
}
