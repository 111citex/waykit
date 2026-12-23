package io.github.waykit.android;

import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.os.Bundle;
import android.text.Editable;
import android.text.InputType;
import android.text.Selection;
import android.text.SpannableStringBuilder;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;

/** What every waykit app's activity builds on; its own loads the app's library.
 *
 *  It's the app's window, and an unseen text field the keyboard types in: Android's keyboards only
 *  talk to Java. Everything typed is told to waykit, which draws the real field. */
public class WaykitActivity extends NativeActivity {

    /** What's in the field now, and what's selected in it. */
    static native void typed(String text, int start, int end);

    private Field field;
    private Splash splash;

    @Override protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        splash = Splash.over(this, splash());
        field = new Field(this);
        addContentView(field, new ViewGroup.LayoutParams(1, 1));
    }

    /** What the app's first page looks like before it's there: see {@link Splash.Page}. */
    protected Splash.Page splash() { return page -> {}; }

    @Override protected void onDestroy() {
        if (splash != null) splash.gone();
        super.onDestroy();
    }

    // What follows is called by waykit, from its own thread.

    /** How many frames the display shows in a second, now. */
    float refreshRate() { return getWindowManager().getDefaultDisplay().getRefreshRate(); }

    /** The first picture is on the screen, so the one that stood in for it can go. */
    void ready() { runOnUiThread(() -> { if (splash != null) splash.fade(); splash = null; }); }

    /** The text that was copied last, or null. */
    protected String copied() {
        ClipData clip = getSystemService(ClipboardManager.class).getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) return null;
        CharSequence text = clip.getItemAt(0).coerceToText(this);
        return text == null || text.length() == 0 ? null : text.toString();
    }

    protected void copy(String text) {
        getSystemService(ClipboardManager.class).setPrimaryClip(ClipData.newPlainText("", text));
    }

    void showKeyboard(String text, int start, int end) {
        runOnUiThread(() -> {
            field.set(text, start, end);
            field.setFocusable(true);
            field.setFocusableInTouchMode(true);
            field.requestFocus();
            keyboard().restartInput(field);
            keyboard().showSoftInput(field, 0);
        });
    }

    void hideKeyboard() {
        runOnUiThread(() -> keyboard().hideSoftInputFromWindow(field.getWindowToken(), 0));
    }

    /** The text or selection changed by other means than the keyboard: a tap, a paste. */
    void changed(String text, int start, int end) {
        runOnUiThread(() -> {
            boolean same = text.contentEquals(field.text);
            field.set(text, start, end);
            if (same) keyboard().updateSelection(field, start, end, -1, -1);
            else keyboard().restartInput(field);
        });
    }

    private InputMethodManager keyboard() {
        return (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
    }

    private final class Field extends View {
        final Editable text = new SpannableStringBuilder();

        Field(Context context) { super(context); }

        void set(String to, int start, int end) {
            if (!to.contentEquals(text)) text.replace(0, text.length(), to);
            BaseInputConnection.removeComposingSpans(text);
            Selection.setSelection(text, clamp(start), clamp(end));
        }

        private int clamp(int at) { return Math.max(0, Math.min(at, text.length())); }

        @Override public boolean onCheckIsTextEditor() { return true; }

        @Override public InputConnection onCreateInputConnection(EditorInfo info) {
            info.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_AUTO_CORRECT
                | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES | InputType.TYPE_TEXT_FLAG_MULTI_LINE;
            info.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_FLAG_NO_EXTRACT_UI;
            info.initialSelStart = Selection.getSelectionStart(text);
            info.initialSelEnd = Selection.getSelectionEnd(text);
            return new Typing(this);
        }
    }

    private final class Typing extends BaseInputConnection {
        private final Field field;
        private int batch;

        Typing(Field field) { super(field, true); this.field = field; }

        @Override public Editable getEditable() { return field.text; }

        private boolean tell(boolean done) {
            if (batch == 0) {
                int start = Selection.getSelectionStart(field.text), end = Selection.getSelectionEnd(field.text);
                typed(field.text.toString(), start, end);
                keyboard().updateSelection(field, start, end, getComposingSpanStart(field.text), getComposingSpanEnd(field.text));
            }
            return done;
        }

        @Override public boolean beginBatchEdit() { batch++; return true; }
        @Override public boolean endBatchEdit() { if (batch > 0) batch--; tell(true); return batch > 0; }
        @Override public boolean commitText(CharSequence t, int at) { return tell(super.commitText(t, at)); }
        @Override public boolean setComposingText(CharSequence t, int at) { return tell(super.setComposingText(t, at)); }
        @Override public boolean setComposingRegion(int a, int b) { return tell(super.setComposingRegion(a, b)); }
        @Override public boolean finishComposingText() { return tell(super.finishComposingText()); }
        @Override public boolean deleteSurroundingText(int a, int b) { return tell(super.deleteSurroundingText(a, b)); }
        @Override public boolean deleteSurroundingTextInCodePoints(int a, int b) { return tell(super.deleteSurroundingTextInCodePoints(a, b)); }
        @Override public boolean setSelection(int a, int b) { return tell(super.setSelection(a, b)); }
        @Override public boolean performEditorAction(int action) { return commitText("\n", 1); }

        @Override public boolean sendKeyEvent(KeyEvent event) {
            if (event.getAction() != KeyEvent.ACTION_DOWN) return true;
            int a = Selection.getSelectionStart(field.text), b = Selection.getSelectionEnd(field.text);
            switch (event.getKeyCode()) {
                case KeyEvent.KEYCODE_DEL:
                    if (a != b) field.text.delete(Math.min(a, b), Math.max(a, b));
                    else super.deleteSurroundingTextInCodePoints(1, 0);
                    return tell(true);
                case KeyEvent.KEYCODE_ENTER: return commitText("\n", 1);
                default:
                    int c = event.getUnicodeChar();
                    return c == 0 || commitText(new String(Character.toChars(c)), 1);
            }
        }
    }
}
