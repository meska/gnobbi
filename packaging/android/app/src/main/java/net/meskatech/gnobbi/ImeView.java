package net.meskatech.gnobbi;

import android.content.Context;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.View;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;

/**
 * NativeActivity offers the IME no InputConnection, so Gboard sends raw key events and anything outside the key map
 * (€ • é, emoji) is lost. This 1x1 focused view gives it one. NO_SUGGESTIONS keeps Gboard from composing
 * (VISIBLE_PASSWORD did too, but hid the emoji key; checked on Gboard API 35): it commits finished text (commitText)
 * and sends DEL/ENTER as key events; the engine's text field does the editing.
 * This view serves every field, secret ones included (passwords, passphrase, recovery key), so IME_FLAG_NO_PERSONALIZED_LEARNING
 * stops the keyboard learning from them; NO_SUGGESTIONS alone is no protection.
 * shortcut: no autocorrect or predictions, upgrade by mapping setComposingText to egui Ime events.
 */
final class ImeView extends View {
    interface Sink {
        void text(String s);

        void key(int keyCode);
    }

    private final Sink sink;

    ImeView(Context c, Sink sink) {
        super(c);
        this.sink = sink;
        setFocusable(true);
        setFocusableInTouchMode(true);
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
        out.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
        out.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_ENTER_ACTION
                | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING;
        return new BaseInputConnection(this, false) {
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
                if (e.getAction() == KeyEvent.ACTION_DOWN) sink.key(e.getKeyCode());
                return true;
            }
        };
    }
}
