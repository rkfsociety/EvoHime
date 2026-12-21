package com.evohime.android;

import android.content.Context;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import java.io.File;
import java.io.ByteArrayOutputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.Locale;
import org.json.JSONObject;

/** Downloads and verifies a release in private storage. */
final class VerifiedAndroidUpdate {
    interface Progress { void transferred(long bytes); }
    private static final String RELEASE = "https://github.com/rkfsociety/EvoHime/releases/download/android-latest/EvoHime-Android.apk";

    static String readProvenance(String version, long size, String digest) throws Exception {
        URL url = new URL("https://github.com/rkfsociety/EvoHime/releases/download/android-latest/latest.json");
        for (int redirects = 0; redirects <= 5; redirects++) {
            if (!allowed(url)) throw new IOException("Недопустимый адрес метаданных");
            HttpURLConnection connection = (HttpURLConnection) url.openConnection();
            connection.setInstanceFollowRedirects(false);
            connection.setConnectTimeout(12000);
            connection.setReadTimeout(15000);
            connection.setUseCaches(false);
            try {
                int code = connection.getResponseCode();
                if (code == 301 || code == 302 || code == 303 || code == 307 || code == 308) {
                    String location = connection.getHeaderField("Location");
                    if (location == null) throw new IOException("Нет адреса перенаправления");
                    url = new URL(url, location);
                    continue;
                }
                if (code != 200) throw new IOException("Метаданные происхождения недоступны");
                ByteArrayOutputStream bytes = new ByteArrayOutputStream();
                try (InputStream in = connection.getInputStream()) {
                    byte[] buffer = new byte[1024];
                    int n;
                    while ((n = in.read(buffer)) != -1) {
                        if (bytes.size() + n > 16384) throw new IOException("Слишком большие метаданные");
                        bytes.write(buffer, 0, n);
                    }
                }
                JSONObject json = new JSONObject(bytes.toString("UTF-8"));
                String commit = json.getString("source_commit");
                if (!commit.matches("[0-9a-fA-F]{40}") || !version.equals(json.getString("version"))
                    || size != json.getLong("size") || !digest.equalsIgnoreCase(json.getString("digest")))
                    throw new IOException("Метаданные происхождения не совпадают");
                return commit;
            } finally {
                connection.disconnect();
            }
        }
        throw new IOException("Слишком много перенаправлений");
    }

    static boolean allowed(URL url) {
        String host = url.getHost().toLowerCase(Locale.ROOT);
        return "https".equals(url.getProtocol()) && url.getUserInfo() == null
            && (url.getPort() == -1 || url.getPort() == 443)
            && (host.equals("github.com") || host.equals("release-assets.githubusercontent.com")
                || host.equals("objects.githubusercontent.com"));
    }

    static File download(Context context, AndroidUpdate update, Progress progress) throws Exception {
        File file = File.createTempFile("android-update-", ".apk", context.getCacheDir());
        boolean verified = false;
        try {
            URL url = new URL(RELEASE);
            for (int redirects = 0; redirects <= 5; redirects++) {
                if (!allowed(url)) throw new IOException("Недопустимый адрес загрузки");
                HttpURLConnection connection = (HttpURLConnection) url.openConnection();
                connection.setInstanceFollowRedirects(false);
                connection.setConnectTimeout(20000);
                connection.setReadTimeout(30000);
                connection.setUseCaches(false);
                try {
                    int code = connection.getResponseCode();
                    if (code == 301 || code == 302 || code == 303 || code == 307 || code == 308) {
                        String location = connection.getHeaderField("Location");
                        if (location == null) throw new IOException("Нет адреса перенаправления");
                        url = new URL(url, location);
                        continue;
                    }
                    if (code != 200) throw new IOException("Ошибка загрузки HTTP " + code);
                    long length = connection.getContentLengthLong();
                    if (length >= 0 && length != update.size) throw new IOException("Размер APK не совпадает");
                    MessageDigest digest = MessageDigest.getInstance("SHA-256");
                    long total = 0;
                    try (InputStream in = connection.getInputStream(); FileOutputStream out = new FileOutputStream(file)) {
                        byte[] buffer = new byte[65536];
                        int count;
                        while ((count = in.read(buffer)) != -1) {
                            total += count;
                            if (total > update.size) throw new IOException("Размер APK превышен");
                            out.write(buffer, 0, count);
                            digest.update(buffer, 0, count);
                            progress.transferred(total);
                        }
                    }
                    StringBuilder hex = new StringBuilder();
                    for (byte b : digest.digest()) hex.append(String.format(Locale.ROOT, "%02x", b & 255));
                    verifyDigest(update, total, hex.toString());
                    verifyPackage(context, file, update.version);
                    verified = true;
                    return file;
                } finally {
                    connection.disconnect();
                }
            }
            throw new IOException("Слишком много перенаправлений");
        } finally {
            if (!verified) file.delete();
        }
    }

    static void verifyDigest(AndroidUpdate update, long size, String hash) throws IOException {
        if (size != update.size || !update.digest.substring(7).equalsIgnoreCase(hash))
            throw new IOException("Размер или SHA-256 APK не совпадает");
    }

    static void verifyForInstall(Context context, File file, AndroidUpdate update) throws Exception {
        if (!file.getCanonicalFile().getParentFile().equals(context.getCacheDir().getCanonicalFile())
            || !file.getName().matches("android-update-[0-9]+\\.apk") || file.length()!=update.size)
            throw new IOException("Недопустимый файл обновления");
        MessageDigest digest=MessageDigest.getInstance("SHA-256");
        try (InputStream in=new java.io.FileInputStream(file)) {
            byte[] buffer=new byte[65536];
            int n;
            while((n=in.read(buffer))!=-1)digest.update(buffer,0,n);
        }
        StringBuilder hex=new StringBuilder();
        for(byte b:digest.digest())hex.append(String.format(Locale.ROOT,"%02x",b & 255));
        verifyDigest(update,file.length(),hex.toString());
        verifyPackage(context,file,update.version);
    }

    private static void verifyPackage(Context context, File file, String version) throws Exception {
        PackageManager pm = context.getPackageManager();
        int flags = PackageManager.GET_SIGNING_CERTIFICATES;
        PackageInfo incoming = pm.getPackageArchiveInfo(file.getAbsolutePath(), flags);
        PackageInfo installed = pm.getPackageInfo(context.getPackageName(), flags);
        if (incoming == null || !context.getPackageName().equals(incoming.packageName)
            || !version.equals(incoming.versionName) || incoming.getLongVersionCode() <= installed.getLongVersionCode())
            throw new IOException("Пакет или версия APK не совпадает");
        if (incoming.signingInfo == null || installed.signingInfo == null
            || !Arrays.equals(incoming.signingInfo.getApkContentsSigners(), installed.signingInfo.getApkContentsSigners()))
            throw new IOException("Подпись APK не совпадает");
    }
}
