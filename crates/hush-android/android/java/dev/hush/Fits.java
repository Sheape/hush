package dev.hush;

import android.content.Context;
import android.graphics.Paint;
import android.util.TypedValue;

/** Whether a notification shows all of a text wherever it also shows its buttons. */
final class Fits {
    /** What Android puts beside the text: margins, the app's icon and the arrow. */
    private static final int BESIDE = 170;

    /** A notification that slides in has buttons and one line of text, cut off at its end. */
    static boolean whole(Context context, String text) {
        if (text.indexOf('\n') >= 0) return false;
        float scale = context.getResources().getDisplayMetrics().density;
        Paint paint = new Paint();
        paint.setTextSize(TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 14,
                context.getResources().getDisplayMetrics()));
        int width = context.getResources().getDisplayMetrics().widthPixels;
        return paint.measureText(text) <= width - BESIDE * scale;
    }
}
