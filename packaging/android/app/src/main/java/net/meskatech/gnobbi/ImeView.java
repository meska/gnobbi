package net.meskatech.gnobbi;

import android.content.Context;
import android.graphics.Rect;
import android.text.InputType;
import android.net.Uri;
import android.util.SparseArray;
import android.util.Log;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewStructure;
import android.view.autofill.AutofillManager;
import android.view.autofill.AutofillValue;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import androidx.core.view.inputmethod.InputContentInfoCompat;
import androidx.core.view.inputmethod.EditorInfoCompat;
import androidx.core.view.inputmethod.InputConnectionCompat;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * NativeActivity offers the IME no InputConnection, so Gboard sends raw key events and anything outside the key map
 * (€ • é, emoji) is lost. This 1x1 focused view gives it one. NO_SUGGESTIONS keeps Gboard from composing
 * (VISIBLE_PASSWORD did too, but hid the emoji key; checked on Gboard API 35): it commits finished text (commitText)
 * and sends DEL/ENTER (and the number row of password fields) as key events; the engine's text field does the editing.
 * This view serves every field, secret ones included (passwords, passphrase, recovery key), so IME_FLAG_NO_PERSONALIZED_LEARNING
 * stops the keyboard learning from them; NO_SUGGESTIONS alone is no protection.
 * It is also the Autofill host of the sign-in form: the egui fields are not Views, so the two it shows (user, password) are
 * virtual children with fixed ids; the engine says which one has the focus and where it is (focusField). Never log a value.
 * Keyboard images (GIF/WebP/PNG, commitContent): the same view, in the same InputConnection: MainActivity.onCreate adds it with addContentView
 * and it keeps the focus, so text, emoji and keys are untouched; the connection is only wrapped (InputConnectionCompat) and the EditorInfo lists the
 * three mime types. The file is read in a worker thread, at most MAX_CONTENT bytes, and goes to Native.onContent.
 * shortcut: no autocorrect or predictions, upgrade by mapping setComposingText to egui Ime events.
 */
final class ImeView extends View {
    interface Sink {
        void text(String s);

        void key(int keyCode);

        /** The keyboard's «Paste»: the system clipboard's text. */
        default void paste(String s) {}

        /** The Autofill service filled the form: a null value was not part of the answer. */
        void autofill(String user, String password);

        /** A keyboard sticker/GIF/image (`mime`, whole file); false = the engine refused it. Called off the UI thread. */
        default boolean content(String mime, byte[] bytes) {
            return false;
        }
    }

    static final long MAX_CONTENT = 25L << 20;
    static final String[] CONTENT_MIMES = {"image/gif", "image/webp", "image/png"};

    static final int USER = 1, PASSWORD = 2;

    private final Sink sink;
    private final Rect[] bounds = {null, new Rect(), new Rect()}; // window coordinates, by virtual id
    private int entered;
    static final int TEXT = 0, SECRET = 1, URI = 2, EMAIL = 3; // as in autofill.rs
    private int keyboard = TEXT; // of the focused engine field
    private final AtomicBoolean reading = new AtomicBoolean(); // one file in memory at a time

    ImeView(Context c, Sink sink) {
        super(c);
        this.sink = sink;
        setFocusable(true);
        setFocusableInTouchMode(true);
        setImportantForAutofill(IMPORTANT_FOR_AUTOFILL_YES);
    }

    private AutofillManager manager() {
        AutofillManager m = getContext().getSystemService(AutofillManager.class);
        return m != null && m.isEnabled() ? m : null; // no service: nothing to tell
    }

    @Override
    public void onProvideAutofillVirtualStructure(ViewStructure structure, int flags) {
        int[] at = new int[2];
        getLocationInWindow(at);
        structure.setChildCount(2);
        for (int id = USER; id <= PASSWORD; id++) {
            ViewStructure c = structure.newChild(id - 1);
            c.setAutofillId(structure.getAutofillId(), id);
            c.setAutofillType(AUTOFILL_TYPE_TEXT);
            c.setAutofillHints(new String[] {id == USER ? AUTOFILL_HINT_USERNAME : AUTOFILL_HINT_PASSWORD});
            c.setClassName("android.widget.EditText");
            c.setInputType(InputType.TYPE_CLASS_TEXT | (id == USER ? InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS : InputType.TYPE_TEXT_VARIATION_PASSWORD));
            c.setFocusable(true);
            c.setVisibility(VISIBLE);
            Rect r = bounds[id];
            c.setDimens(r.left - at[0], r.top - at[1], 0, 0, r.width(), r.height());
        }
    }

    @Override
    public void autofill(SparseArray<AutofillValue> values) {
        String user = null, password = null;
        for (int i = 0; i < values.size(); i++) {
            AutofillValue v = values.valueAt(i);
            if (v == null || !v.isText()) continue;
            if (values.keyAt(i) == USER) user = v.getTextValue().toString();
            else if (values.keyAt(i) == PASSWORD) password = v.getTextValue().toString();
        }
        if (user != null || password != null) sink.autofill(user, password);
    }

    /**
     * The engine's form: `rects` = left, top, right, bottom of the user field then of the password field (window pixels);
     * `id` = the one with the focus, 0 for none.
     */
    void focusField(int id, int[] rects) {
        bounds[USER].set(rects[0], rects[1], rects[2], rects[3]);
        bounds[PASSWORD].set(rects[4], rects[5], rects[6], rects[7]);
        AutofillManager m = manager();
        if (m == null) return;
        if (entered != 0 && entered != id) m.notifyViewExited(this, entered);
        entered = id;
        if (id != 0) m.notifyViewEntered(this, id, bounds[id]); // again when the field moved: the dropdown follows it
    }

    /** The values the user typed, so the service can offer to save them after commit. */
    void values(String user, String password) {
        AutofillManager m = manager();
        if (m == null) return;
        m.notifyValueChanged(this, USER, AutofillValue.forText(user));
        m.notifyValueChanged(this, PASSWORD, AutofillValue.forText(password));
    }

    /** The form is gone: `commit` after a sign-in (the service offers to save), else the session is dropped. */
    void end(boolean commit) {
        entered = 0;
        AutofillManager m = manager();
        if (m == null) return;
        if (commit) m.commit(); else m.cancel();
    }

    /** A new input type needs a new connection: the keyboard stays up and reads it. */
    void setKeyboard(int value) {
        if (keyboard == value) return;
        keyboard = value;
        InputMethodManager imm = getContext().getSystemService(InputMethodManager.class);
        if (imm != null) imm.restartInput(this);
    }

    @Override
    public boolean onCheckIsTextEditor() {
        return true;
    }

    /** The native side shows the keyboard for the decor view; the IME only accepts that if this view serves it. */
    @Override
    public boolean checkInputConnectionProxy(View v) {
        return v == getRootView();
    }

    @Override
    public InputConnection onCreateInputConnection(EditorInfo out) {
        // No type asks for auto-caps or autocorrect. Exact fields also say what they are: plain text makes Gboard add a
        // space after a dot. MULTI_LINE only for prose.
        out.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                | (keyboard == SECRET ? InputType.TYPE_TEXT_VARIATION_PASSWORD
                : keyboard == URI ? InputType.TYPE_TEXT_VARIATION_URI
                : keyboard == EMAIL ? InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS
                : InputType.TYPE_TEXT_FLAG_MULTI_LINE);
        out.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_ENTER_ACTION
                | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING;
        EditorInfoCompat.setContentMimeTypes(out, CONTENT_MIMES);
        InputConnection base = new BaseInputConnection(this, false) {
            @Override
            public boolean commitText(CharSequence text, int newCursorPosition) {
                sink.text(text.toString());
                return true;
            }

            @Override
            public boolean setComposingText(CharSequence text, int newCursorPosition) {
                sink.text(text.toString()); // a keyboard that composes anyway: take the text as final
                return true;
            }

            @Override
            public boolean deleteSurroundingText(int before, int after) {
                for (int i = 0; i < before; i++) sink.key(KeyEvent.KEYCODE_DEL);
                for (int i = 0; i < after; i++) sink.key(KeyEvent.KEYCODE_FORWARD_DEL);
                return true;
            }

            @Override
            public boolean sendKeyEvent(KeyEvent e) {
                if (e.getAction() != KeyEvent.ACTION_DOWN) return true;
                int code = e.getKeyCode();
                int c = e.getUnicodeChar(); // Gboard's number row (password fields) types with key events
                if (code == KeyEvent.KEYCODE_PASTE || (code == KeyEvent.KEYCODE_V && e.isCtrlPressed())) paste();
                else if (c > 0 && !Character.isISOControl(c)) sink.text(new String(Character.toChars(c))); // c < 0: dead key
                else sink.key(code);
                return true;
            }

            @Override
            public boolean performContextMenuAction(int id) {
                if (id != android.R.id.paste && id != android.R.id.pasteAsPlainText) return super.performContextMenuAction(id);
                paste();
                return true;
            }

            private void paste() {
                String text = MainActivity.clipboardText(getContext());
                if (text != null) sink.paste(text);
            }
        };
        return InputConnectionCompat.createWrapper(base, out, (info, flags, opts) -> commit(info, flags));
    }

    /** Takes the picked file, one at a time, on a worker thread (a 25 MiB read must not block the UI); true = accepted for reading. */
    private boolean commit(InputContentInfoCompat info, int flags) {
        String mime = info.getDescription().getMimeTypeCount() > 0 ? info.getDescription().getMimeType(0) : null;
        if (!java.util.Arrays.asList(CONTENT_MIMES).contains(mime)) return false;
        Uri uri = info.getContentUri();
        // Never read our own providers (received files, caches) on a keyboard's say-so.
        if (!"content".equals(uri.getScheme()) || ShareIntake.ours(getContext(), uri)) return false;
        if (!reading.compareAndSet(false, true)) return false;
        if ((flags & InputConnectionCompat.INPUT_CONTENT_GRANT_READ_URI_PERMISSION) != 0) {
            try {
                info.requestPermission();
            } catch (RuntimeException e) {
                reading.set(false);
                return false;
            }
        }
        new Thread(() -> {
            try (InputStream in = getContext().getContentResolver().openInputStream(uri)) {
                byte[] bytes = in == null ? null : read(in, MAX_CONTENT);
                if (bytes != null) sink.content(mime, bytes);
            } catch (IOException | RuntimeException | OutOfMemoryError e) {
                Log.w("Gnobbi", "keyboard content not read: " + e.getClass().getSimpleName()); // never the uri
            } finally {
                info.releasePermission();
                reading.set(false);
            }
        }, "ime-content").start();
        return true;
    }

    /** Whole stream, or null as soon as it exceeds `max` (counted while reading, nothing past the limit is kept). */
    static byte[] read(InputStream in, long max) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buf = new byte[16 << 10];
        long total = 0;
        for (int n; (n = in.read(buf)) >= 0; ) {
            total += n;
            if (total > max) return null;
            out.write(buf, 0, n);
        }
        return out.toByteArray();
    }
}
