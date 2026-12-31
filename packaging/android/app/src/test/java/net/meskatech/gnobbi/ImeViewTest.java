package net.meskatech.gnobbi;

import static org.junit.Assert.*;

import android.view.KeyEvent;
import android.view.View;
import android.view.autofill.AutofillValue;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import androidx.test.core.app.ApplicationProvider;
import java.io.IOException;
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
            public void paste(String s) { got.add("p:" + s); }
            public void key(int code) { got.add("k:" + code); }
            public void autofill(String u, String p) { got.add("a:" + u + "/" + p); }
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
            public void autofill(String u, String p) {}
        });
        EditorInfo ei = new EditorInfo();
        v.onCreateInputConnection(ei);
        assertEquals(android.text.InputType.TYPE_CLASS_TEXT, ei.inputType & android.text.InputType.TYPE_MASK_CLASS);
        assertEquals(0, ei.inputType & android.text.InputType.TYPE_MASK_VARIATION); // password variations hide the emoji key
        assertNotEquals(0, ei.inputType & android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        assertNotEquals(0, ei.imeOptions & EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING); // secret fields share this view
    }

    @Test public void secretFieldsAreDeclaredAsPasswordsAndPasteStaysUnchanged() {
        String pasted = " Zz-Test--\"Aa\" 'bB'  ... -- x ";
        ImeView v = new ImeView(ApplicationProvider.getApplicationContext(), new ImeView.Sink() {
            public void text(String s) {}
            public void paste(String s) { got.add(s); }
            public void key(int code) {}
            public void autofill(String u, String p) {}
        });
        ((android.content.ClipboardManager) v.getContext().getSystemService(android.content.Context.CLIPBOARD_SERVICE))
                .setPrimaryClip(android.content.ClipData.newPlainText("", pasted));
        for (boolean secret : new boolean[] {true, false}) {
            v.setKeyboard(secret ? ImeView.SECRET : ImeView.TEXT);
            EditorInfo ei = new EditorInfo();
            v.onCreateInputConnection(ei).performContextMenuAction(android.R.id.paste);
            assertEquals(secret ? android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD : 0, ei.inputType & android.text.InputType.TYPE_MASK_VARIATION);
            assertNotEquals(0, ei.inputType & android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
            assertEquals(0, ei.inputType & (android.text.InputType.TYPE_TEXT_FLAG_AUTO_CORRECT | android.text.InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
                    | android.text.InputType.TYPE_TEXT_FLAG_CAP_WORDS | android.text.InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS));
        }
        assertEquals(List.of(pasted, pasted), got);
    }

    @Test public void exactFieldsGetAKeyboardThatRewritesNothing() {
        ImeView v = new ImeView(ApplicationProvider.getApplicationContext(), new ImeView.Sink() {
            public void text(String s) {}
            public void key(int code) {}
            public void autofill(String u, String p) {}
        });
        int exact = android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
        int[][] cases = {
            {ImeView.URI, exact | android.text.InputType.TYPE_TEXT_VARIATION_URI},
            {ImeView.EMAIL, exact | android.text.InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS},
            {ImeView.SECRET, exact | android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD},
            {ImeView.TEXT, exact | android.text.InputType.TYPE_TEXT_FLAG_MULTI_LINE},
        };
        for (int[] c : cases) {
            v.setKeyboard(c[0]);
            EditorInfo ei = new EditorInfo();
            v.onCreateInputConnection(ei);
            assertEquals("kind " + c[0], c[1], ei.inputType);
        }
    }

    /** The keyboard's own «Paste» button: the text of the system clipboard must reach the engine. */
    @Test public void theKeyboardPasteActionDeliversTheSystemClipboard() {
        android.content.Context app = ApplicationProvider.getApplicationContext();
        ((android.content.ClipboardManager) app.getSystemService(android.content.Context.CLIPBOARD_SERVICE))
                .setPrimaryClip(android.content.ClipData.newPlainText("", "da fuori"));
        assertTrue(connection().performContextMenuAction(android.R.id.paste));
        assertEquals(List.of("p:da fuori"), got);
    }

    @Test public void pasteKeysDeliverTheClipboardAndAnEmptyOneDeliversNothing() {
        android.content.Context app = ApplicationProvider.getApplicationContext();
        android.content.ClipboardManager cm = (android.content.ClipboardManager) app.getSystemService(android.content.Context.CLIPBOARD_SERVICE);
        InputConnection c = connection();
        c.performContextMenuAction(android.R.id.pasteAsPlainText); // nothing copied yet
        cm.setPrimaryClip(android.content.ClipData.newPlainText("", "x"));
        c.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_PASTE));
        c.sendKeyEvent(new KeyEvent(0, 0, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_V, 0, KeyEvent.META_CTRL_ON));
        assertEquals(List.of("p:x", "p:x"), got);
        cm.setPrimaryClip(android.content.ClipData.newRawUri("", android.net.Uri.parse("content://a/b")));
        assertNull(MainActivity.clipboardText(app)); // a copied file is not pasted as its address
    }

    @Test public void editingKeysAndDeletesBecomeKeys() {
        InputConnection c = connection();
        c.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL));
        c.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DEL));
        c.deleteSurroundingText(2, 0);
        assertEquals(List.of("k:67", "k:67", "k:67"), got);
    }

    /** Gboard's number row (password fields) sends key events, not commitText. */
    @Test public void printableKeysBecomeText() {
        InputConnection c = connection();
        for (int code : new int[] {KeyEvent.KEYCODE_2, KeyEvent.KEYCODE_A, KeyEvent.KEYCODE_SPACE, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_TAB}) {
            c.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, code));
            c.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, code));
        }
        assertEquals(List.of("t:2", "t:a", "t: ", "k:66", "k:61"), got);
    }

    @Test public void autofillAnswerReachesTheEngineWithBothValues() {
        InputConnection unused = connection();
        ImeView v = new ImeView(ApplicationProvider.getApplicationContext(), new ImeView.Sink() {
            public void text(String s) {}
            public void key(int code) {}
            public void autofill(String u, String p) { got.add("a:" + u + "/" + p); }
        });
        assertEquals(View.IMPORTANT_FOR_AUTOFILL_YES, v.getImportantForAutofill());
        android.util.SparseArray<AutofillValue> a = new android.util.SparseArray<>();
        a.put(ImeView.USER, AutofillValue.forText("@marco:example.org"));
        a.put(ImeView.PASSWORD, AutofillValue.forText("pässwörd"));
        v.autofill(a);
        a.remove(ImeView.USER);
        v.autofill(a);
        v.autofill(new android.util.SparseArray<>()); // nothing usable: nothing delivered
        assertEquals(List.of("a:@marco:example.org/pässwörd", "a:null/pässwörd"), got);
    }

    @Test public void formEventsWithoutAnAutofillServiceDoNothing() {
        ImeView v = new ImeView(ApplicationProvider.getApplicationContext(), new ImeView.Sink() {
            public void text(String s) {}
            public void key(int code) {}
            public void autofill(String u, String p) { fail(); }
        });
        v.focusField(ImeView.PASSWORD, new int[] {0, 0, 10, 10, 0, 20, 10, 30});
        v.values("u", "p");
        v.end(true);
        v.end(false);
    }

    @Test public void keyboardContentIsAdvertisedAndReadWithinTheLimit() throws Exception {
        EditorInfo ei = new EditorInfo();
        new ImeView(ApplicationProvider.getApplicationContext(), new ImeView.Sink() {
            public void text(String s) {}
            public void key(int code) {}
            public void autofill(String u, String p) {}
        }).onCreateInputConnection(ei);
        assertArrayEquals(new String[] {"image/gif", "image/webp", "image/png"}, androidx.core.view.inputmethod.EditorInfoCompat.getContentMimeTypes(ei));
        assertEquals(10, ImeView.read(new java.io.ByteArrayInputStream(new byte[10]), 10).length);
        assertNull(ImeView.read(new java.io.ByteArrayInputStream(new byte[11]), 10)); // stops at the limit, not after loading it all
    }

    @Test public void commitDeliversOnlyForeignContentUrisOfAllowedMimes() throws Exception {
        android.content.Context ctx = ApplicationProvider.getApplicationContext();
        List<String> delivered = java.util.Collections.synchronizedList(new ArrayList<>());
        EditorInfo ei = new EditorInfo();
        InputConnection ic = new ImeView(ctx, new ImeView.Sink() {
            public void text(String s) {}
            public void key(int code) {}
            public void autofill(String u, String p) {}
            public boolean content(String mime, byte[] b) { delivered.add(mime + ":" + new String(b)); return true; }
        }).onCreateInputConnection(ei);
        String[][] cases = {
            {"content://net.meskatech.gnobbi.files/received/x", "image/png", "false"},
            {"content://0@net.meskatech.gnobbi.files/received/y", "image/png", "false"},
            {"content://com.example.keyboard/j", "image/jpeg", "false"},
            {"content://com.example.keyboard/z", "image/png", "true"},
        };
        for (String[] c : cases) {
            org.robolectric.Shadows.shadowOf(ctx.getContentResolver()).registerInputStream(android.net.Uri.parse(c[0]), new java.io.ByteArrayInputStream(("B" + c[0]).getBytes()));
            boolean ok = androidx.core.view.inputmethod.InputConnectionCompat.commitContent(ic, ei,
                    new androidx.core.view.inputmethod.InputContentInfoCompat(android.net.Uri.parse(c[0]), new android.content.ClipDescription("p", new String[] {c[1]}), null), 0, null);
            assertEquals(c[0], Boolean.parseBoolean(c[2]), ok);
            if (ok) for (int i = 0; i < 100 && delivered.isEmpty(); i++) Thread.sleep(50); // the read is off-thread
        }
        assertEquals(List.of("image/png:Bcontent://com.example.keyboard/z"), delivered);
    }

    @Test public void aSecondCommitWhileOneIsBeingReadIsRefused() throws Exception {
        android.content.Context ctx = ApplicationProvider.getApplicationContext();
        java.util.concurrent.CountDownLatch release = new java.util.concurrent.CountDownLatch(1);
        EditorInfo ei = new EditorInfo();
        InputConnection ic = new ImeView(ctx, new ImeView.Sink() {
            public void text(String s) {}
            public void key(int code) {}
            public void autofill(String u, String p) {}
            public boolean content(String mime, byte[] b) { return true; }
        }).onCreateInputConnection(ei);
        android.net.Uri first = android.net.Uri.parse("content://com.example.keyboard/slow");
        android.net.Uri second = android.net.Uri.parse("content://com.example.keyboard/other");
        org.robolectric.Shadows.shadowOf(ctx.getContentResolver()).registerInputStream(first, new java.io.InputStream() {
            public int read() throws IOException {
                try { release.await(); } catch (InterruptedException e) { throw new IOException(e); }
                return -1;
            }
        });
        org.robolectric.Shadows.shadowOf(ctx.getContentResolver()).registerInputStream(second, new java.io.ByteArrayInputStream(new byte[1]));
        try {
            assertTrue(androidx.core.view.inputmethod.InputConnectionCompat.commitContent(ic, ei,
                    new androidx.core.view.inputmethod.InputContentInfoCompat(first, new android.content.ClipDescription("p", new String[] {"image/png"}), null), 0, null));
            assertFalse(androidx.core.view.inputmethod.InputConnectionCompat.commitContent(ic, ei,
                    new androidx.core.view.inputmethod.InputContentInfoCompat(second, new android.content.ClipDescription("p", new String[] {"image/png"}), null), 0, null));
        } finally {
            release.countDown();
        }
    }

    /** Counts the restarts: without one the keyboard keeps the input type of the field it was opened on. */
    @org.robolectric.annotation.Implements(android.view.inputmethod.InputMethodManager.class)
    public static class Restarts extends org.robolectric.shadows.ShadowInputMethodManager {
        static int count;

        @org.robolectric.annotation.Implementation
        protected void restartInput(View v) { count++; }
    }

    @Test @Config(shadows = Restarts.class) public void aChangeOfSecrecyRestartsTheKeyboardInput() {
        ImeView v = new ImeView(ApplicationProvider.getApplicationContext(), new ImeView.Sink() {
            public void text(String s) {}
            public void key(int code) {}
            public void autofill(String u, String p) {}
        });
        Restarts.count = 0;
        v.setKeyboard(ImeView.URI);
        v.setKeyboard(ImeView.URI);
        assertEquals(1, Restarts.count);
        v.setKeyboard(ImeView.SECRET);
        assertEquals(2, Restarts.count);
    }
}
