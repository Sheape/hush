package dev.hush;

import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import dev.gpui.mobile.GpuiInputActivity;

/** The window. GPUI draws all of it. */
public class MainActivity extends GpuiInputActivity {
    private static volatile MainActivity shown;

    @Override protected void onCreate(Bundle state) {
        Phone.start(this);
        super.onCreate(state);
        if (state == null) follow(getIntent());
    }

    /** Asks for notifications as soon as there is a machine that may need the user. */
    static void paired() {
        MainActivity window = shown;
        String notices = "android.permission.POST_NOTIFICATIONS";
        if (window == null || Build.VERSION.SDK_INT < 33
                || window.checkSelfPermission(notices) == PackageManager.PERMISSION_GRANTED) {
            return;
        }
        window.runOnUiThread(() -> window.requestPermissions(new String[] {notices}, 1));
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        follow(intent);
    }

    /** A notification leads to a thread, a pairing link to the form for a new machine. */
    private void follow(Intent intent) {
        String thread = intent.getStringExtra("thread");
        if (thread != null) Phone.open(thread);
        Uri link = intent.getData();
        if (link != null) Phone.link(link.toString());
    }

    @Override protected void onStart() {
        super.onStart();
        shown = this;
        if (Phone.isLinked()) paired();
        Phone.front(true);
        Phone.listen();
    }

    @Override protected void onStop() {
        shown = null;
        Phone.front(false);
        super.onStop();
    }

    /** GPUI has taken every Back that has a meaning inside the app. */
    @Override public void onBackPressed() {
        moveTaskToBack(true);
    }

    /**
     * GPUI cannot start twice in one process (gpui-mobile #121), so a process whose window
     * is gone is of no use for the next one. Android starts the service again by itself.
     */
    @Override protected void onDestroy() {
        super.onDestroy();
        android.os.Process.killProcess(android.os.Process.myPid());
    }
}
