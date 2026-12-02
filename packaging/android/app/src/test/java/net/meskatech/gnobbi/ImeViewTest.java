package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.view.KeyEvent;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import androidx.test.core.app.ApplicationProvider;
import java.util.ArrayList;
import java.util.List;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.annotation.Config;
import org.robolectric.RobolectricTestRunner;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class ImeViewTest {
    private final List<String> got = new ArrayList<>();

    private InputConnection connection() {
        ImeView v = new ImeView(ApplicationProvider.getApplicationContext(), new ImeView.Sink() {
            public void text(String s) { got.add("t:" + s); }
            public void key(int code) { got.add("k:" + code); }
        });
        assertTrue(v.onCheckIsTextEditor());
        return v.onCreateInputConnection(new EditorInfo());
    }

    @Test public void nonAsciiCommitsAreDeliveredUnchanged() {
        InputConnection c = connection();
        for (String s : new String[] {"€", "•", "é", "perché", "👍", "👨‍👩‍👧"}) assertTrue(c.commitText(s, 1));
        assertEquals(List.of("t:€", "t:•", "t:é", "t:perché", "t:👍", "t:👨‍👩‍👧"), got);
    }

    @Test public void inputTypeAllowsEmojiKey() {
        ImeView v = new ImeView(ApplicationProvider.getApplicationContext(), new ImeView.Sink() {
            public void text(String s) {}
            public void key(int code) {}
        });
        EditorInfo ei = new EditorInfo();
        v.onCreateInputConnection(ei);
        assertEquals(android.text.InputType.TYPE_CLASS_TEXT, ei.inputType & android.text.InputType.TYPE_MASK_CLASS);
        assertEquals(0, ei.inputType & android.text.InputType.TYPE_MASK_VARIATION); // password variations hide the emoji key
        assertNotEquals(0, ei.inputType & android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        assertNotEquals(0, ei.imeOptions & EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING); // secret fields share this view
    }

    @Test public void editingKeysAndDeletesBecomeKeys() {
        InputConnection c = connection();
        c.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL));
        c.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DEL));
        c.deleteSurroundingText(2, 0);
        assertEquals(List.of("k:67", "k:67", "k:67"), got);
    }
}
