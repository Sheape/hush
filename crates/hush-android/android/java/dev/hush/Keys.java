package dev.hush;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * Pairing tokens, encrypted with a key that never leaves the Android Keystore. Each is tied
 * to its machine, so one cannot be passed off as another's.
 */
final class Keys {
    private static final String KEY = "pairing";

    static synchronized void write(Context context, String machine, String token) throws Exception {
        Cipher cipher = cipher();
        cipher.init(Cipher.ENCRYPT_MODE, key());
        cipher.updateAAD(bytes(machine));
        byte[] secret = cipher.doFinal(bytes(token));
        String kept = text(cipher.getIV()) + " " + text(secret);
        if (!file(context).edit().putString(machine, kept).commit()) {
            throw new java.io.IOException("Android could not write the file");
        }
    }

    static synchronized String read(Context context, String machine) throws Exception {
        String kept = file(context).getString(machine, null);
        if (kept == null) return null;
        String[] parts = kept.split(" ");
        Cipher cipher = cipher();
        byte[] nonce = Base64.decode(parts[0], Base64.NO_WRAP);
        cipher.init(Cipher.DECRYPT_MODE, key(), new GCMParameterSpec(128, nonce));
        cipher.updateAAD(bytes(machine));
        byte[] token = cipher.doFinal(Base64.decode(parts[1], Base64.NO_WRAP));
        return new String(token, StandardCharsets.UTF_8);
    }

    static synchronized void remove(Context context, String machine) {
        file(context).edit().remove(machine).commit();
    }

    private static SecretKey key() throws Exception {
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        SecretKey known = (SecretKey) store.getKey(KEY, null);
        if (known != null) return known;
        KeyGenerator maker =
                KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        int use = KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT;
        maker.init(new KeyGenParameterSpec.Builder(KEY, use)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        return maker.generateKey();
    }

    private static Cipher cipher() throws Exception {
        return Cipher.getInstance("AES/GCM/NoPadding");
    }

    private static SharedPreferences file(Context context) {
        return context.getSharedPreferences("tokens", Context.MODE_PRIVATE);
    }

    private static byte[] bytes(String text) {
        return text.getBytes(StandardCharsets.UTF_8);
    }

    private static String text(byte[] bytes) {
        return Base64.encodeToString(bytes, Base64.NO_WRAP);
    }
}
