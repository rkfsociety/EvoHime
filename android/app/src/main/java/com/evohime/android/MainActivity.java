package com.evohime.android;

import android.app.Activity;
import android.os.Bundle;
import android.content.Intent;
import android.net.Uri;
import android.graphics.Color;
import android.widget.*;
import android.view.View;
import android.graphics.drawable.GradientDrawable;
import android.view.WindowInsets;
import org.json.*;
import java.net.*;
import java.io.*;
import java.nio.charset.StandardCharsets;

public final class MainActivity extends Activity {
    private TextView status;
    private Button check, download;
    private String asset;
    private long assetSize;
    private String assetDigest;
    private ProgressBar progress;
    private File readyApk;
    private boolean busy;
    private static final String REPO = "https://github.com/rkfsociety/EvoHime/releases/download/";
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        LinearLayout layout = new LinearLayout(this);
        layout.setOrientation(LinearLayout.VERTICAL);
        int p = (int)(24 * getResources().getDisplayMetrics().density);
        layout.setPadding(p,p,p,p);
        layout.setOnApplyWindowInsetsListener((v, insets) -> {
            android.graphics.Insets bars = android.os.Build.VERSION.SDK_INT >= 30 ? insets.getInsets(WindowInsets.Type.systemBars()) : android.graphics.Insets.of(insets.getSystemWindowInsetLeft(), insets.getSystemWindowInsetTop(), insets.getSystemWindowInsetRight(), insets.getSystemWindowInsetBottom());
            v.setPadding(p + bars.left, p + bars.top, p + bars.right, p + bars.bottom);
            return insets;
        });
        layout.setBackgroundColor(Color.rgb(17,21,32));
        TextView title = new TextView(this);
        title.setText("EvoHime"); title.setTextSize(32); title.setTextColor(Color.WHITE);
        layout.addView(title);
        TextView subtitle = new TextView(this);
        subtitle.setText("ANDROID  •  ЛОКАЛЬНЫЙ ЭКЗЕМПЛЯР"); subtitle.setTextColor(Color.rgb(150,180,210)); subtitle.setTextSize(12);
        layout.addView(subtitle);
        LinearLayout panel = new LinearLayout(this); panel.setOrientation(LinearLayout.VERTICAL); panel.setPadding(p,p,p,p);
        GradientDrawable surface = new GradientDrawable(); surface.setColor(Color.rgb(31,40,56)); surface.setCornerRadius(p); panel.setBackground(surface);
        LinearLayout.LayoutParams panelParams = new LinearLayout.LayoutParams(-1,-2); panelParams.topMargin=p; layout.addView(panel,panelParams);
        status = new TextView(this); status.setTextColor(Color.WHITE); status.setTextSize(16);
        status.setText("Android " + BuildConfig.VERSION_NAME + "\nCore: пока не подключён");
        panel.addView(status);
        check = new Button(this); check.setText("Проверить обновления"); panel.addView(check);
        download = new Button(this); download.setText("Скачать APK"); download.setEnabled(false); panel.addView(download);
        progress = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        progress.setMax(100); progress.setVisibility(View.GONE); panel.addView(progress);
        check.setOnClickListener(v -> checkUpdates());
        download.setOnClickListener(v -> { if (readyApk != null) installReady(); else if (asset != null) fetchApk(); });
        setContentView(layout);
    }
    private void checkUpdates() {
        check.setEnabled(false); download.setEnabled(false); asset = null; readyApk = null; download.setText("Скачать APK");
        status.setText("Проверка GitHub…");
        new Thread(() -> {
            String message; String candidate = null; String available = null; long size = 0; String digest = "";
            try {
                long best = version(BuildConfig.VERSION_NAME);
                for (int page = 1; page <= 20; page++) {
                    URL url = new URL("https://api.github.com/repos/rkfsociety/EvoHime/releases?per_page=100&page=" + page);
                    JSONArray releases = new JSONArray(readText(url.toString(), true));
                    for (int i=0;i<releases.length();i++) {
                        JSONObject release = releases.getJSONObject(i);
                        String tag = release.optString("tag_name");
                        if (!tag.matches("android-v[0-9]+\\.[0-9]+\\.[0-9]+") || release.optBoolean("draft") || release.optBoolean("prerelease")) continue;
                        long code = version(tag.substring(9));
                        if(code <= best) continue;
                        JSONArray assets = release.getJSONArray("assets");
                        for(int k=0;k<assets.length();k++) {
                            JSONObject a = assets.getJSONObject(k);
                            String expected = REPO + tag + "/EvoHime-Android.apk";
                            if(a.optString("browser_download_url").equals(expected)) { best=code; candidate=expected; available=tag.substring(9); size=a.optLong("size"); digest=a.optString("digest", ""); break; }
                        }
                    }
                    if(releases.length()<100) break;
                    if(page==20) throw new IOException("Release pagination limit");
                }
                message = candidate == null ? "Обновлений нет" : "Доступно обновление: "+available;
             } catch(Exception e) {
                try {
                    JSONObject fallback = new JSONObject(readText("https://github.com/rkfsociety/EvoHime/releases/download/android-update/latest.json", false));
                    String v=fallback.getString("version");
                    if (!v.matches("[0-9]+\\.[0-9]+\\.[0-9]+")) throw new IOException("Invalid update version");
                    if(version(v)>version(BuildConfig.VERSION_NAME)) {
                        size=fallback.getLong("size"); digest=fallback.getString("digest");
                        if(size<=0 || size>536870912L || !digest.matches("sha256:[0-9a-fA-F]{64}")) throw new IOException("Invalid update metadata");
                        candidate=REPO+"android-v"+v+"/EvoHime-Android.apk";
                        message="Доступно обновление: "+v+" (резервный канал)";
                    } else { candidate=null; message="Обновлений нет (резервный канал)"; }
                } catch(Exception fallbackError) {
                    candidate=null; message="Ошибка проверки GitHub: "+e.getMessage()+"\nРезервный канал: "+fallbackError.getMessage();
                }
            }
            final String result=message, link=candidate, hash=digest; final long bytes=size;
            runOnUiThread(() -> { if(isFinishing() || isDestroyed()) return; asset=link; assetSize=bytes; assetDigest=hash; status.setText(result+"\nУстановлено: "+BuildConfig.VERSION_NAME); check.setEnabled(true); download.setEnabled(link!=null); });
        }).start();
    }
    private String readText(String address, boolean api) throws Exception {
        IOException last=null;
        for(int attempt=0;attempt<3;attempt++) {
            HttpURLConnection conn=(HttpURLConnection)new URL(address).openConnection();
            try {
                conn.setConnectTimeout(12000); conn.setReadTimeout(15000);
                conn.setRequestProperty("User-Agent","EvoHime-Android/"+BuildConfig.VERSION_NAME);
                conn.setRequestProperty("Accept",api?"application/vnd.github+json":"application/json");
                if(api) conn.setRequestProperty("X-GitHub-Api-Version","2022-11-28");
                int code=conn.getResponseCode();
                if(code!=200) {
                    IOException error=new IOException("HTTP "+code+" ("+new URL(address).getHost()+")");
                    if(code==404 || code==401 || code==403) throw error;
                    throw error;
                }
                try(InputStream in=conn.getInputStream(); ByteArrayOutputStream out=new ByteArrayOutputStream()) {
                    byte[] buf=new byte[8192]; int n;
                    while((n=in.read(buf))!=-1) {if(out.size()+n>16000000) throw new IOException("Response too large"); out.write(buf,0,n);}
                    return out.toString(StandardCharsets.UTF_8.name());
                }
            } catch(IOException e) {last=e; if(e.getMessage()!=null && e.getMessage().matches("HTTP (401|403|404).*")) break;}
            finally {conn.disconnect();}
            if(attempt<2) Thread.sleep(1000L*(attempt+1));
        }
        throw last==null?new IOException("Network error"):last;
    }
    private void fetchApk() {
        if (busy) return;
        busy=true; check.setEnabled(false); download.setEnabled(false);
        progress.setVisibility(View.VISIBLE); progress.setProgress(0);
        status.setText("Загрузка APK…");
        final String link=asset, digest=assetDigest; final long expected=assetSize;
        new Thread(() -> {
            File file=new File(getCacheDir(),"update.apk");
            try {
                if(expected<=0 || expected>536870912L) throw new IOException("Invalid APK size");
                java.security.MessageDigest sha=java.security.MessageDigest.getInstance("SHA-256");
                HttpURLConnection c=(HttpURLConnection)new URL(link).openConnection();
                c.setConnectTimeout(20000); c.setReadTimeout(30000);
                long total=0; int last=-1;
                try(InputStream in=c.getInputStream(); FileOutputStream out=new FileOutputStream(file)) {
                    byte[] buf=new byte[65536]; int n;
                    while((n=in.read(buf))!=-1) {
                        total+=n; if(total>expected) throw new IOException("APK size mismatch");
                        out.write(buf,0,n); sha.update(buf,0,n);
                        int pct=(int)(total*100/expected);
                        if(pct!=last) { last=pct; runOnUiThread(()->{progress.setProgress(pct); status.setText("Загрузка APK: "+pct+"%");}); }
                    }
                } finally { c.disconnect(); }
                if(total!=expected) throw new IOException("APK size mismatch");
                StringBuilder hex=new StringBuilder(); for(byte b:sha.digest()) hex.append(String.format(java.util.Locale.ROOT,"%02x",b & 255));
                if(digest.startsWith("sha256:") && !digest.substring(7).equalsIgnoreCase(hex.toString())) throw new IOException("SHA-256 mismatch");
                verifyApk(file);
                runOnUiThread(()->{if(isDestroyed()) return; busy=false; readyApk=file; progress.setVisibility(View.GONE); status.setText("APK проверен. Готов к установке."); download.setText("Установить обновление"); download.setEnabled(true); check.setEnabled(true); installReady();});
            } catch(Exception e) {
                file.delete();
                runOnUiThread(()->{if(isDestroyed()) return; busy=false; progress.setVisibility(View.GONE); status.setText("Ошибка загрузки: "+e.getMessage()); check.setEnabled(true); download.setEnabled(true);});
            }
        }).start();
    }
    private void verifyApk(File file) throws Exception {
        android.content.pm.PackageManager pm=getPackageManager();
        int flags=android.content.pm.PackageManager.GET_SIGNING_CERTIFICATES;
        android.content.pm.PackageInfo incoming=pm.getPackageArchiveInfo(file.getAbsolutePath(),flags);
        android.content.pm.PackageInfo installed=pm.getPackageInfo(getPackageName(),flags);
        if(incoming==null || !getPackageName().equals(incoming.packageName) || incoming.getLongVersionCode()<=installed.getLongVersionCode()) throw new IOException("Invalid package or version");
        if(incoming.signingInfo==null || installed.signingInfo==null || !java.util.Arrays.equals(incoming.signingInfo.getApkContentsSigners(),installed.signingInfo.getApkContentsSigners())) throw new IOException("APK signature mismatch");
    }
    private void installReady() {
        if(readyApk==null || busy) return;
        if(!getPackageManager().canRequestPackageInstalls()) {
            status.setText("Разрешите установку из EvoHime, затем нажмите «Установить обновление».");
            startActivity(new Intent(android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,Uri.parse("package:"+getPackageName())));
            return;
        }
        busy=true; download.setEnabled(false); check.setEnabled(false);
        final File file=readyApk;
        new Thread(()->{
            android.content.pm.PackageInstaller installer=getPackageManager().getPackageInstaller();
            int id=-1;
            try {
                verifyApk(file);
                android.content.pm.PackageInstaller.SessionParams params=new android.content.pm.PackageInstaller.SessionParams(android.content.pm.PackageInstaller.SessionParams.MODE_FULL_INSTALL);
                params.setAppPackageName(getPackageName()); params.setSize(file.length());
                if(android.os.Build.VERSION.SDK_INT>=31) params.setRequireUserAction(android.content.pm.PackageInstaller.SessionParams.USER_ACTION_REQUIRED);
                id=installer.createSession(params);
                try(android.content.pm.PackageInstaller.Session session=installer.openSession(id); InputStream in=new FileInputStream(file)) {
                    try(OutputStream out=session.openWrite("base.apk",0,file.length())) {
                        byte[] buf=new byte[65536]; int n; while((n=in.read(buf))!=-1) out.write(buf,0,n); session.fsync(out);
                    }
                    Intent callback=new Intent(this,InstallResultReceiver.class);
                    android.app.PendingIntent pending=android.app.PendingIntent.getBroadcast(this,id,callback,android.app.PendingIntent.FLAG_UPDATE_CURRENT | (android.os.Build.VERSION.SDK_INT>=31 ? android.app.PendingIntent.FLAG_MUTABLE : 0));
                    session.commit(pending.getIntentSender());
                }
                runOnUiThread(()->{busy=false; status.setText("Подтвердите установку Android."); check.setEnabled(true); download.setEnabled(true);});
            } catch(Exception e) {
                if(id>=0) try {installer.abandonSession(id);} catch(Exception ignored) {}
                runOnUiThread(()->{busy=false; status.setText("Ошибка установки: "+e.getMessage()); check.setEnabled(true); download.setEnabled(true);});
            }
        }).start();
    }
    private static long version(String s) {
        String[] parts=s.split("\\.");
        if(parts.length!=3) throw new IllegalArgumentException("version");
        long a=Long.parseLong(parts[0]), b=Long.parseLong(parts[1]), c=Long.parseLong(parts[2]);
        if(a>999999 || b>999 || c>999 || a<0 || b<0 || c<0) throw new IllegalArgumentException("version");
        return a*1000000+b*1000+c;
    }
}
