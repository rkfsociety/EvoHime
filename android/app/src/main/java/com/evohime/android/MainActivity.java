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
        check.setOnClickListener(v -> checkUpdates());
        download.setOnClickListener(v -> { if(asset != null) { try { startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(asset))); } catch(android.content.ActivityNotFoundException e) { status.setText("Не найден браузер для загрузки APK"); } } });
        setContentView(layout);
    }
    private void checkUpdates() {
        check.setEnabled(false); download.setEnabled(false); asset = null;
        status.setText("Проверка GitHub…");
        new Thread(() -> {
            String message; String candidate = null; String available = null;
            try {
                long best = version(BuildConfig.VERSION_NAME);
                for (int page = 1; page <= 20; page++) {
                    URL url = new URL("https://api.github.com/repos/rkfsociety/EvoHime/releases?per_page=100&page=" + page);
                    HttpURLConnection conn = (HttpURLConnection) url.openConnection();
                    conn.setConnectTimeout(15000); conn.setReadTimeout(15000);
                    conn.setRequestProperty("Accept","application/vnd.github+json");
                    conn.setRequestProperty("User-Agent","EvoHime-Android/"+BuildConfig.VERSION_NAME);
                    JSONArray releases;
                    try (InputStream in = conn.getInputStream(); ByteArrayOutputStream out = new ByteArrayOutputStream()) {
                        byte[] buf = new byte[8192]; int n;
                        while ((n = in.read(buf)) != -1) { if(out.size()+n > 16000000) throw new IOException("Response too large"); out.write(buf,0,n); }
                        releases = new JSONArray(out.toString(StandardCharsets.UTF_8.name()));
                    } finally { conn.disconnect(); }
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
                            if(a.optString("browser_download_url").equals(expected)) { best=code; candidate=expected; available=tag.substring(9); break; }
                        }
                    }
                    if(releases.length()<100) break;
                    if(page==20) throw new IOException("Release pagination limit");
                }
                message = candidate == null ? "Обновлений нет" : "Доступно обновление: "+available;
            } catch(Exception e) { message = "Ошибка проверки: " + e.getClass().getSimpleName() + (e.getMessage()==null ? "" : "\\n"+e.getMessage()); candidate=null; }
            final String result=message, link=candidate;
            runOnUiThread(() -> { if(isFinishing() || isDestroyed()) return; asset=link; status.setText(result+"\nУстановлено: "+BuildConfig.VERSION_NAME); check.setEnabled(true); download.setEnabled(link!=null); });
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
