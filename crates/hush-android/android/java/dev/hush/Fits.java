package dev.hush;

import android.content.Context;
import android.graphics.Paint;
import android.util.TypedValue;

final class Fits {
    private static final int BESIDE = 170;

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
