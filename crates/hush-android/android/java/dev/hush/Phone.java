package dev.hush;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.PowerManager;
import android.provider.Settings;
import android.service.notification.StatusBarNotification;

/** What Rust asks of Android, and Android of Rust. The Rust half is in src/android. */
final class Phone {
    static final int LINK = 1;
    private static final int ASK = 2;
    static final String ALLOW = "dev.hush.ALLOW";
    static final String DENY = "dev.hush.DENY";

    private static Context app;
    /** The words of the lasting notification, `null` without a machine to listen to. */
    private static String linked;

    static {
        System.loadLibrary("hush_android");
    }

    // To Rust --------------------------------------------------------------------------

    private static native void start(String files, float textScale);
    static native void front(boolean yes);
    static native void wake();
    static native void answer(String machine, String request, boolean allow);
    static native void open(String thread);
    static native void link(String url);

    static synchronized void start(Context context) {
        if (app != null) return;
        app = context.getApplicationContext();
        NotificationChannel link =
                new NotificationChannel("link", "Connection", NotificationManager.IMPORTANCE_LOW);
        link.setDescription("Shows that hush listens to your machines.");
        link.setShowBadge(false);
        NotificationChannel ask =
                new NotificationChannel("ask", "Needs you", NotificationManager.IMPORTANCE_HIGH);
        ask.setDescription("An agent wants to be allowed something or has a question.");
        manager().createNotificationChannel(link);
        manager().createNotificationChannel(ask);
        start(app.getFilesDir().getPath(), app.getResources().getConfiguration().fontScale);
    }

    // From Rust, on any thread. All take and give text. ---------------------------------

    static String name() {
        String given = Settings.Global.getString(app.getContentResolver(), "device_name");
        return given == null ? Build.MODEL : given;
    }

    static String token(String machine) throws Exception {
        return Keys.read(app, machine);
    }

    static String keep(String machine, String token) throws Exception {
        Keys.write(app, machine, token);
        return null;
    }

    static String forget(String machine) {
        Keys.remove(app, machine);
        return null;
    }

    static String show(String machine, String request, String thread, String title, String place,
            String text, String answerable) {
        String tag = machine + "/" + request;
        Notification quiet = new Notification.Builder(app, "ask")
                .setSmallIcon(R.drawable.notice)
                .setContentTitle("An agent needs you")
                .build();
        Notification.Builder notice = new Notification.Builder(app, "ask")
                .setSmallIcon(R.drawable.notice)
                .setContentTitle(title)
                .setSubText(place)
                .setContentText(text)
                .setStyle(new Notification.BigTextStyle().bigText(text))
                .setContentIntent(open(tag, thread))
                .setCategory(Notification.CATEGORY_MESSAGE)
                .setOnlyAlertOnce(true)
                // Another device may cut the text short and keep the buttons.
                .setLocalOnly(true)
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(quiet);
        if (Build.VERSION.SDK_INT >= 29) notice.setAllowSystemGeneratedContextualActions(false);
        if (answerable.equals("yes") && Fits.whole(app, text)) {
            notice.addAction(answer("Allow", ALLOW, tag));
            notice.addAction(answer("Deny", DENY, tag));
        } else {
            notice.addAction(new Notification.Action.Builder(null, "Open", open(tag, thread)).build());
        }
        manager().notify(tag, ASK, notice.build());
        return null;
    }

    /** What of a machine is on show, one request a line. */
    static String shown(String machine) {
        StringBuilder all = new StringBuilder();
        for (StatusBarNotification one : manager().getActiveNotifications()) {
            String tag = one.getTag();
            if (one.getId() == ASK && tag != null && tag.startsWith(machine + "/")) {
                all.append(tag.substring(machine.length() + 1)).append('\n');
            }
        }
        return all.toString();
    }

    static String withdraw(String machine, String request) {
        manager().cancel(machine + "/" + request, ASK);
        return null;
    }

    static String failed(String machine, String request, String why) {
        String tag = machine + "/" + request;
        manager().notify(tag, ASK, new Notification.Builder(app, "ask")
                .setSmallIcon(R.drawable.notice)
                .setContentTitle("Your answer was not sent")
                .setContentText(why + " Open hush to answer.")
                .setStyle(new Notification.BigTextStyle().bigText(why + " Open hush to answer."))
                .setContentIntent(open(tag, null))
                .setAutoCancel(true)
                .setLocalOnly(true)
                .build());
        return null;
    }

    /** What the lasting notification says. Nothing: there is no machine to listen to. */
    static synchronized String say(String words) {
        boolean listening = linked != null;
        linked = words.isEmpty() ? null : words;
        if (linked == null) {
            LinkService.stop();
        } else if (listening) {
            manager().notify(LINK, link());
        } else {
            listen();
            MainActivity.paired();
        }
        return null;
    }

    static synchronized boolean isLinked() {
        return linked != null;
    }

    /** Start the service, if there is something to listen to and Android allows it now. */
    static synchronized void listen() {
        if (linked == null) return;
        try {
            app.startForegroundService(new Intent(app, LinkService.class));
        } catch (IllegalStateException tooLate) {
            // Not on screen any more. The next look at the app starts it.
        }
    }

    static String openUrl(String url) {
        start(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
        return null;
    }

    static String notificationSettings() {
        start(new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, app.getPackageName()));
        return null;
    }

    static String batterySettings() {
        start(new Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                Uri.parse("package:" + app.getPackageName())));
        return null;
    }

    /** Whether Android lets the connection be while the phone sleeps: "yes" or "no". */
    static String unrestricted() {
        PowerManager power = app.getSystemService(PowerManager.class);
        return power.isIgnoringBatteryOptimizations(app.getPackageName()) ? "yes" : "no";
    }

    // ----------------------------------------------------------------------------------

    static synchronized Notification link() {
        return new Notification.Builder(app, "link")
                .setSmallIcon(R.drawable.notice)
                .setContentTitle(linked == null ? "No machine is connected" : linked)
                .setContentIntent(open("link", null))
                .setGroup("link") // or Android puts it among what needs the user
                .setOngoing(true)
                .build();
    }

    private static Notification.Action answer(String label, String action, String tag) {
        Intent intent = new Intent(app, LinkService.class)
                .setAction(action).setData(Uri.fromParts("hush-request", tag, null));
        PendingIntent press =
                PendingIntent.getForegroundService(app, 0, intent, PendingIntent.FLAG_IMMUTABLE);
        Notification.Action.Builder button = new Notification.Action.Builder(null, label, press);
        // Whoever finds the phone locked must not allow things.
        if (Build.VERSION.SDK_INT >= 31) button.setAuthenticationRequired(true);
        return button.build();
    }

    private static PendingIntent open(String tag, String thread) {
        Intent intent = new Intent(app, MainActivity.class)
                .setAction("dev.hush.OPEN/" + tag).putExtra("thread", thread);
        return PendingIntent.getActivity(app, 0, intent,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    private static void start(Intent intent) {
        app.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
    }

    private static NotificationManager manager() {
        return app.getSystemService(NotificationManager.class);
    }
}
