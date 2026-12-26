package dev.hush;

import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import dev.gpui.mobile.GpuiInputActivity;

public class MainActivity extends GpuiInputActivity {
    private static volatile MainActivity shown;

    @Override protected void onCreate(Bundle state) {
        Phone.start(this);
        super.onCreate(state);
        if (state == null) follow(getIntent());
    }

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

    private void follow(Intent intent) {
        String thread = intent.getStringExtra("thread");
        String request = intent.getStringExtra("request");
        if (thread != null) Phone.open(thread, request == null ? "" : request);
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

    static MainActivity current() {
        return shown;
    }

    @Override protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        if (code == PageFile.REQUEST) PageFile.finish(result, data);
    }

    @Override public void onBackPressed() {
        moveTaskToBack(true);
    }

    @Override protected void onDestroy() {
        super.onDestroy();
        android.os.Process.killProcess(android.os.Process.myPid());
    }
}
