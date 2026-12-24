package net.meskatech.gnobbi;

import static org.junit.Assert.assertEquals;

import android.app.Activity;
import android.view.Window;
import android.view.WindowManager.LayoutParams;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

/** ImeView holds the focus from onCreate: with an unspecified state Android opens the keyboard on entry. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class StartKeyboardTest {
    @Test public void enteringTheAppKeepsTheKeyboardClosed() {
        Window w = Robolectric.buildActivity(Activity.class).create().get().getWindow();
        w.setSoftInputMode(LayoutParams.SOFT_INPUT_STATE_UNSPECIFIED | LayoutParams.SOFT_INPUT_ADJUST_RESIZE); // what NativeActivity.onCreate does
        MainActivity.keyboardClosedOnEntry(w);
        int mode = w.getAttributes().softInputMode;
        assertEquals(LayoutParams.SOFT_INPUT_STATE_HIDDEN, mode & LayoutParams.SOFT_INPUT_MASK_STATE);
        assertEquals(LayoutParams.SOFT_INPUT_ADJUST_RESIZE, mode & LayoutParams.SOFT_INPUT_MASK_ADJUST);
    }
}
