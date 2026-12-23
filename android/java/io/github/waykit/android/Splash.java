package io.github.waykit.android;

import android.app.Activity;
import android.app.Dialog;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.ColorDrawable;
import android.os.SystemClock;
import android.view.View;
import android.view.Window;
import android.view.WindowManager;

/** Stands in for an app's first page until that's drawn, as iOS's launch screens do: the page's own
 *  shapes, without what's in them. Android draws it itself, so it's there at once, while waykit
 *  still gets the graphics chip ready. That takes several seconds the first time after an
 *  installation; then it also says so. */
public final class Splash {
    /** Draws the shapes of a page. */
    public interface Page { void draw(Pen pen); }

    /** Draws in the units waykit's own pages are laid out in. */
    public static final class Pen {
        private final Canvas canvas;
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final float unit;
        /** How much room there is. */
        public final float width, height;

        Pen(Canvas canvas, float unit) {
            this.canvas = canvas;
            this.unit = unit;
            width = canvas.getWidth() / unit;
            height = canvas.getHeight() / unit;
        }

        public void box(float x, float y, float width, float height, float radius, int color) {
            paint.setColor(color);
            canvas.drawRoundRect(new RectF(x * unit, y * unit, (x + width) * unit, (y + height) * unit), radius * unit, radius * unit, paint);
        }

        /** One line, in the middle of a line's height as waykit has it. */
        public void text(String text, float x, float y, float lineHeight, float size, boolean isBold, int color) {
            paint.setColor(color);
            paint.setTextSize(size * unit);
            paint.setTypeface(isBold ? Typeface.create("sans-serif", Typeface.BOLD) : Typeface.SANS_SERIF);
            Paint.FontMetrics font = paint.getFontMetrics();
            canvas.drawText(text, x * unit, (y + lineHeight / 2) * unit - (font.ascent + font.descent) / 2, paint);
        }

        public float widthOf(String text, float size) {
            paint.setTextSize(size * unit);
            paint.setTypeface(Typeface.SANS_SERIF);
            return paint.measureText(text) / unit;
        }
    }

    /** From when it says that it takes a while, in milliseconds. */
    private static final long LONG = 2000;

    private final Dialog dialog;
    private final View view;

    private Splash(Dialog dialog, View view) {
        this.dialog = dialog;
        this.view = view;
    }

    /** Shows it over the activity, which goes on behind it as if it weren't there. */
    static Splash over(Activity activity, Page page) {
        View view = new Picture(activity, page);
        Dialog dialog = new Dialog(activity, android.R.style.Theme_DeviceDefault_NoActionBar);
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE);
        dialog.setContentView(view);
        Window window = dialog.getWindow();
        window.setBackgroundDrawable(new ColorDrawable(0));
        window.setWindowAnimations(0);
        window.addFlags(WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
            | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS);
        window.clearFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND);
        window.getAttributes().layoutInDisplayCutoutMode = activity.getWindow().getAttributes().layoutInDisplayCutoutMode;
        window.setDecorFitsSystemWindows(false);
        window.setStatusBarColor(0);
        window.setNavigationBarColor(0);
        window.setLayout(WindowManager.LayoutParams.MATCH_PARENT, WindowManager.LayoutParams.MATCH_PARENT);
        dialog.show();
        return new Splash(dialog, view);
    }

    void fade() { view.animate().alpha(0).setDuration(180).withEndAction(this::gone).start(); }

    void gone() { if (dialog.isShowing()) dialog.dismiss(); }

    private static final class Picture extends View {
        private final Page page;
        private final long since = SystemClock.uptimeMillis();

        Picture(Context context, Page page) { super(context); this.page = page; }

        @Override protected void onDraw(Canvas canvas) {
            float unit = getResources().getDisplayMetrics().density;
            Pen pen = new Pen(canvas, unit);
            canvas.drawColor(0xff000000);
            page.draw(pen);
            long waited = SystemClock.uptimeMillis() - since;
            if (waited < LONG) {
                postInvalidateDelayed(LONG - waited);
                return;
            }
            int shown = Math.min(255, (int) ((waited - LONG) * 255 / 300));
            float middle = pen.width / 2, y = pen.height - 112;
            Paint ring = new Paint(Paint.ANTI_ALIAS_FLAG);
            ring.setStyle(Paint.Style.STROKE);
            ring.setStrokeCap(Paint.Cap.ROUND);
            ring.setStrokeWidth(2.6f * unit);
            RectF circle = new RectF((middle - 11) * unit, y * unit, (middle + 11) * unit, (y + 22) * unit);
            ring.setColor(shown / 6 << 24 | 0xffffff);
            canvas.drawArc(circle, 0, 360, false, ring);
            ring.setColor(shown << 24 | 0xffffff);
            canvas.drawArc(circle, waited * 0.36f % 360, 90, false, ring);
            String words = "Getting ready. It only takes this long once.";
            pen.text(words, middle - pen.widthOf(words, 14) / 2, y + 34, 20, 14, false, shown * 7 / 10 << 24 | 0xebebf5);
            postInvalidateOnAnimation();
        }
    }
}
