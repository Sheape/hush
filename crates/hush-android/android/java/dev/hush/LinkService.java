package dev.hush;

import android.app.KeyguardManager;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;

/** Keeps Android from ending the process, and with it the connections. */
public class LinkService extends Service {
    private static LinkService running;

    /** By the service itself, because Android ends an app that stops one before it is up. */
    static void stop() {
        new Handler(Looper.getMainLooper()).post(() -> {
            if (running != null && !Phone.isLinked()) running.stopSelf();
        });
    }

    private final ConnectivityManager.NetworkCallback network =
            new ConnectivityManager.NetworkCallback() {
                @Override public void onAvailable(Network network) {
                    Phone.wake();
                }
            };

    @Override public void onCreate() {
        super.onCreate();
        running = this;
        Phone.start(this);
        getSystemService(ConnectivityManager.class).registerDefaultNetworkCallback(network);
    }

    @Override public int onStartCommand(Intent intent, int flags, int id) {
        // First, whatever it was started for: Android ends an app that is late with this.
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(Phone.LINK, Phone.link(), ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        } else {
            startForeground(Phone.LINK, Phone.link());
        }
        String action = intent == null ? null : intent.getAction();
        boolean answers = Phone.ALLOW.equals(action) || Phone.DENY.equals(action);
        // Android 12 asks for the lock by itself. Before, the press does nothing.
        if (answers && !getSystemService(KeyguardManager.class).isDeviceLocked()) {
            String[] which = intent.getData().getSchemeSpecificPart().split("/");
            Phone.withdraw(which[0], which[1]); // seen, and no second press
            Phone.answer(which[0], which[1], Phone.ALLOW.equals(action));
        }
        stop();
        return START_STICKY;
    }

    @Override public void onDestroy() {
        running = null;
        getSystemService(ConnectivityManager.class).unregisterNetworkCallback(network);
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent) {
        return null;
    }
}
