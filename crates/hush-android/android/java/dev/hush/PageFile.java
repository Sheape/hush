package dev.hush;

import android.app.Activity;
import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Intent;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import android.webkit.MimeTypeMap;

import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.file.Files;
import java.util.Locale;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;

public final class PageFile extends ContentProvider {
    static final int REQUEST = 9011;
    private static volatile Request active;

    private static final class Request {
        final File file;
        final String type;
        final Uri share;
        final CountDownLatch done = new CountDownLatch(1);
        Uri destination;
        String failure;

        Request(File file, boolean save) {
            this.file = file;
            String name = file.getName();
            int dot = name.lastIndexOf('.');
            String extension = dot < 0 ? "" : name.substring(dot + 1).toLowerCase(Locale.ROOT);
            String mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension);
            type = mime != null ? mime : "application/octet-stream";
            share = save ? null : Uri.parse("content://dev.hush.page/" + UUID.randomUUID());
        }

        void start(MainActivity window) {
            if (active != null || MainActivity.current() != window || window.isFinishing()
                    || !window.hasWindowFocus()) {
                failure = "Return to the page and try again.";
                done.countDown();
                return;
            }
            Intent intent = share == null
                    ? new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                            .setType(type).putExtra(Intent.EXTRA_TITLE, file.getName())
                    : new Intent(Intent.ACTION_VIEW).setDataAndType(share, type)
                            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            active = this;
            try {
                window.startActivityForResult(intent, REQUEST);
            } catch (RuntimeException error) {
                active = null;
                failure = share == null ? "Could not choose a destination."
                        : "No app could open this file. Try saving a copy.";
                done.countDown();
            }
        }
    }

    static String ask(MainActivity window, String path, boolean save) throws Exception {
        if (window == null) return "Return to the page and try again.";
        File file = new File(path).getCanonicalFile();
        File folder = file.getParentFile();
        if (!file.isFile() || !folder.getName().startsWith("hush-page-")
                || !window.getCacheDir().getCanonicalFile().equals(folder.getParentFile())) {
            return "The temporary copy is no longer available.";
        }
        Request request = new Request(file, save);
        window.runOnUiThread(() -> request.start(window));
        request.done.await();
        if (request.failure != null) return request.failure;
        if (!save || request.destination == null) return null;
        if (!"content".equals(request.destination.getScheme())) return "Invalid destination.";
        try (OutputStream output = window.getContentResolver().openOutputStream(request.destination, "wt")) {
            if (output == null) return "Could not write to this destination.";
            Files.copy(file.toPath(), output);
        } catch (IOException | RuntimeException error) {
            return "Could not save the file. Try a different destination.";
        }
        return "saved";
    }

    static void finish(int result, Intent data) {
        Request request = active;
        if (request == null) return;
        active = null;
        if (request.share == null && result == Activity.RESULT_OK) {
            request.destination = data == null ? null : data.getData();
            if (request.destination == null) request.failure = "Invalid destination.";
        }
        request.done.countDown();
    }

    private static Request lookup(Uri uri) {
        Request request = active;
        return request != null && uri.equals(request.share) ? request : null;
    }

    @Override public boolean onCreate() { return true; }

    @Override public String getType(Uri uri) {
        Request request = lookup(uri);
        return request == null ? null : request.type;
    }

    @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        Request request = lookup(uri);
        if (request == null || !"r".equals(mode)) throw new FileNotFoundException();
        return ParcelFileDescriptor.open(request.file, ParcelFileDescriptor.MODE_READ_ONLY);
    }

    @Override public Cursor query(Uri uri, String[] columns, String selection, String[] args, String order) {
        Request request = lookup(uri);
        if (request == null) return null;
        if (columns == null) columns = new String[] {OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
        MatrixCursor cursor = new MatrixCursor(columns, 1);
        MatrixCursor.RowBuilder row = cursor.newRow();
        for (String column : columns) {
            if (OpenableColumns.DISPLAY_NAME.equals(column)) row.add(request.file.getName());
            else if (OpenableColumns.SIZE.equals(column)) row.add(request.file.length());
            else row.add(null);
        }
        return cursor;
    }

    @Override public Uri insert(Uri uri, ContentValues values) { throw new UnsupportedOperationException(); }
    @Override public int update(Uri uri, ContentValues values, String where, String[] args) {
        throw new UnsupportedOperationException();
    }
    @Override public int delete(Uri uri, String where, String[] args) { throw new UnsupportedOperationException(); }
}
