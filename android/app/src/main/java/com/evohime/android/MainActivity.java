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
    private TextView status, nativeStatus, homeState, hiveState, agentsState, modulesState;
    private LinearLayout pages;
    private final java.util.ArrayList<View> screens=new java.util.ArrayList<>();
    private final java.util.ArrayList<TextView> tabs=new java.util.ArrayList<>();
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
        int p = dp(16);
        layout.setPadding(p,p,p,p);
        layout.setOnApplyWindowInsetsListener((v, insets) -> {
            android.graphics.Insets bars = android.os.Build.VERSION.SDK_INT >= 30 ? insets.getInsets(WindowInsets.Type.systemBars()) : android.graphics.Insets.of(insets.getSystemWindowInsetLeft(), insets.getSystemWindowInsetTop(), insets.getSystemWindowInsetRight(), insets.getSystemWindowInsetBottom());
            v.setPadding(p + bars.left, p + bars.top, p + bars.right, p + bars.bottom);
            return insets;
        });
        layout.setBackground(new GradientDrawable(GradientDrawable.Orientation.TL_BR,new int[]{0xff111827,0xff17152c,0xff0b1220}));
        TextView title = new TextView(this);
        title.setText("EvoHime"); title.setTextSize(22); title.setTextColor(Color.WHITE);
        layout.addView(title);
        TextView subtitle = new TextView(this);
        subtitle.setText("Локальный экземпляр"); subtitle.setTextColor(Color.rgb(150,180,210)); subtitle.setTextSize(12);
        layout.addView(subtitle);
        pages=new LinearLayout(this); pages.setOrientation(LinearLayout.VERTICAL); layout.addView(pages,new LinearLayout.LayoutParams(-1,0,1));
        homeState=screen("Ева","Локальный интеллект","Текстовый диалог через LiteRouter. Настройте ключ и модель.");
        hiveState=screen("Улей","Honeycomb","Диспетчеризация задач пока отключена.");
        agentsState=screen("Агенты","Реестр мира Hive","Активность агентов пока не подключена.");
        modulesState=screen("Модули","Состояние компонентов","Диагностика общего Rust runtime.");
        ScrollView settingsScroll=new ScrollView(this); settingsScroll.setFillViewport(false); screens.add(settingsScroll); pages.addView(settingsScroll,new LinearLayout.LayoutParams(-1,-1));
        LinearLayout panel = new LinearLayout(this); panel.setOrientation(LinearLayout.VERTICAL); panel.setPadding(p,p,p,p);
        GradientDrawable surface = new GradientDrawable(); surface.setColor(Color.rgb(31,40,56)); surface.setCornerRadius(p); panel.setBackground(surface);
        LinearLayout.LayoutParams panelParams = new LinearLayout.LayoutParams(-1,-2); panelParams.topMargin=p; settingsScroll.addView(panel,new ScrollView.LayoutParams(-1,-2));
        panel.addView(label("Настройки",24,0xfff1f5ff));
        panel.addView(label("LiteRouter",18,0xfff1f5ff));
        EditText key=new EditText(this);key.setHint("API-ключ");key.setInputType(129);key.setSaveEnabled(false);panel.addView(key);
        EditText model=new EditText(this);model.setHint("Идентификатор модели");model.setSingleLine(true);model.setText(getPreferences(0).getString("model",""));panel.addView(model);
        Button save=new Button(this);save.setText("Сохранить настройки ИИ");panel.addView(save);
        save.setOnClickListener(v->{try{if(key.length()>0) ProviderSecret.save(this,key.getText().toString().trim());getPreferences(0).edit().putString("model",model.getText().toString().trim()).apply();key.setText("");Toast.makeText(this,"Настройки сохранены",Toast.LENGTH_SHORT).show();}catch(Exception e){Toast.makeText(this,"Ошибка защищённого хранилища",Toast.LENGTH_LONG).show();}});
        panel.addView(label("Ядро и обновления",13,0xffa5b4cf));
        status = new TextView(this); status.setTextColor(Color.WHITE); status.setTextSize(16);
        status.setText("Android " + BuildConfig.VERSION_NAME);
        panel.addView(status);
        nativeStatus=new TextView(this);
        nativeStatus.setTextColor(Color.WHITE);
        nativeStatus.setText("Rust / SQLite: проверка…");
        panel.addView(nativeStatus);
        Button startCore=new Button(this); startCore.setText("Запустить Core"); panel.addView(startCore);
        Button stopCore=new Button(this); stopCore.setText("Остановить Core"); panel.addView(stopCore);
        Runnable start=()->{
            startCore.setEnabled(false); stopCore.setEnabled(false);
            new Thread(()->{
            String result;
            try { result=NativeBridge.probe(getFilesDir().getAbsolutePath()); }
            catch(LinkageError | RuntimeException e) { result="Rust: "+e.getMessage(); }
            final String report=result;
            runOnUiThread(()->{if(!isDestroyed()){showReport(report); startCore.setEnabled(!report.contains("running")); stopCore.setEnabled(report.contains("running"));}});
        }).start(); };
        startCore.setOnClickListener(v->start.run());
        stopCore.setOnClickListener(v->{startCore.setEnabled(false);stopCore.setEnabled(false);new Thread(()->{String result;try{result=NativeBridge.stop();}catch(LinkageError | RuntimeException e){result="Core: "+e.getMessage();}final String report=result;runOnUiThread(()->{if(!isDestroyed()){showReport(report);startCore.setEnabled(true);stopCore.setEnabled(!report.contains("stopped"));}});}).start();});
        start.run();
        check = new Button(this); check.setText("Проверить обновления"); panel.addView(check);
        download = new Button(this); download.setText("Скачать APK"); download.setEnabled(false); panel.addView(download);
        progress = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        progress.setMax(100); progress.setVisibility(View.GONE); panel.addView(progress);
        check.setOnClickListener(v -> checkUpdates());
        download.setOnClickListener(v -> { if (readyApk != null) installReady(); else if (asset != null) fetchApk(); });
        for(int i=0;i<panel.getChildCount();i++){View child=panel.getChildAt(i); if(child instanceof Button){Button b=(Button)child;b.setAllCaps(false);b.setTextColor(0xffe6edff);b.setBackgroundTintList(new android.content.res.ColorStateList(new int[][]{new int[]{-android.R.attr.state_enabled},new int[]{}},new int[]{0xff252b3b,0xff414969}));b.setTextColor(new android.content.res.ColorStateList(new int[][]{new int[]{-android.R.attr.state_enabled},new int[]{}},new int[]{0xff778197,0xffe6edff}));}}
        LinearLayout nav=new LinearLayout(this); nav.setGravity(android.view.Gravity.CENTER); nav.setPadding(dp(2),dp(8),dp(2),dp(4)); nav.setBackground(glass());
        String[] names={"Ева","Улей","Агенты","Модули","Настройки"}; String[] symbols={"◇","⬡","◎","▦","⚙"};
        for(int i=0;i<names.length;i++){final int index=i;TextView tab=label(names[i],11,0xffa5b4cf); tab.setCompoundDrawablesWithIntrinsicBounds(null,new NavIcon(i),null,null);tab.setCompoundDrawablePadding(dp(5));tab.setGravity(android.view.Gravity.CENTER);tab.setPadding(0,dp(8),0,dp(8));tab.setContentDescription(names[i]);tab.setOnClickListener(v->selectPage(index));tabs.add(tab);nav.addView(tab,new LinearLayout.LayoutParams(0,-2,1));}
        layout.addView(nav); selectPage(state==null?0:state.getInt("page",0)); setContentView(layout);
    }
    private final class NavIcon extends android.graphics.drawable.Drawable {
        private final int kind;
        NavIcon(int kind){this.kind=kind;}
        @Override public int getIntrinsicWidth(){return dp(24);}
        @Override public int getIntrinsicHeight(){return dp(24);}
        @Override public void draw(android.graphics.Canvas c){
            c.save();c.translate(getBounds().left,getBounds().top);c.scale(getBounds().width()/24f,getBounds().height()/24f);
            android.graphics.Paint p=new android.graphics.Paint(3);p.setColor(0xffb7c5ed);p.setStyle(android.graphics.Paint.Style.STROKE);p.setStrokeWidth(1.7f);p.setStrokeCap(android.graphics.Paint.Cap.ROUND);
            if(kind==0||kind==1){android.graphics.Path h=new android.graphics.Path();for(int i=0;i<6;i++){double a=Math.PI*i/3;float x=12+9*(float)Math.cos(a),y=12+9*(float)Math.sin(a);if(i==0)h.moveTo(x,y);else h.lineTo(x,y);}h.close();c.drawPath(h,p);c.drawCircle(12,12,kind==0?3:5,p);}
            else if(kind==2){c.drawCircle(12,7,3,p);c.drawArc(5,12,19,24,180,180,false,p);}
            else if(kind==3){for(int x=4;x<20;x+=9)for(int y=4;y<20;y+=9)c.drawRoundRect(x,y,x+7,y+7,1,1,p);}
            else {c.drawCircle(12,12,7,p);c.drawCircle(12,12,3,p);for(int i=0;i<8;i++){double a=i*Math.PI/4;c.drawLine(12+7*(float)Math.cos(a),12+7*(float)Math.sin(a),12+10*(float)Math.cos(a),12+10*(float)Math.sin(a),p);}}
            c.restore();
        }
        @Override public void setAlpha(int a){}
        @Override public void setColorFilter(android.graphics.ColorFilter f){}
        @Override public int getOpacity(){return android.graphics.PixelFormat.TRANSLUCENT;}
    }
    private int currentPage;
    @Override protected void onSaveInstanceState(Bundle out){super.onSaveInstanceState(out);out.putInt("page",currentPage);}
    private int dp(int value){return Math.round(value*getResources().getDisplayMetrics().density);}
    private GradientDrawable glass(){GradientDrawable d=new GradientDrawable(GradientDrawable.Orientation.TL_BR,new int[]{0xff29334c,0xff202438});d.setCornerRadius(dp(22));d.setStroke(dp(1),0xff414b68);return d;}
    private TextView label(String value,int size,int color){TextView t=new TextView(this);t.setText(value);t.setTextSize(size);t.setTextColor(color);return t;}
    private TextView screen(String title,String eyebrow,String description){
        ScrollView scroll=new ScrollView(this);scroll.setFillViewport(true);LinearLayout content=new LinearLayout(this);content.setOrientation(LinearLayout.VERTICAL);content.setPadding(0,dp(16),0,dp(16));scroll.addView(content);screens.add(scroll);pages.addView(scroll,new LinearLayout.LayoutParams(-1,-1));
        content.addView(label(eyebrow,13,0xffa5b4fc));content.addView(label(title,26,0xfff1f5ff));
        LinearLayout card=new LinearLayout(this);card.setOrientation(LinearLayout.VERTICAL);card.setPadding(dp(20),dp(20),dp(20),dp(20));card.setBackground(glass());LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);lp.topMargin=dp(20);content.addView(card,lp);
        TextView state=label("Подключение…",18,0xffdbeafe);card.addView(state);TextView desc=label(description,15,0xffa5b4cf);desc.setPadding(0,dp(16),0,0);card.addView(desc);
        if(title.equals("Ева")){EditText input=new EditText(this);input.setHint("Сообщение Еве");input.setHintTextColor(0xffa5b4cf);input.setTextColor(0xfff1f5ff);content.addView(input);Button send=new Button(this);send.setText("Отправить");content.addView(send);TextView answer=label("",16,0xffe6edff);answer.setTextIsSelectable(true);content.addView(answer);
        send.setOnClickListener(v->{String prompt=input.getText().toString().trim();if(prompt.isEmpty())return;send.setEnabled(false);answer.setText("Ожидание ответа…");new Thread(()->{String result;try{result=NativeBridge.chat(ProviderSecret.load(this),getPreferences(0).getString("model",""),prompt);}catch(Exception | LinkageError e){result="ERR\nНе удалось выполнить запрос";}final String reply=result;runOnUiThread(()->{if(!isDestroyed()){answer.setText(reply==null?"Ошибка JNI":reply.replaceFirst("^(OK|ERR)\\n",""));send.setEnabled(true);}});}).start();});}
        if(title.equals("Улей")){ImageView diagram=new ImageView(this);diagram.setImageDrawable(new NavIcon(1));diagram.setScaleType(ImageView.ScaleType.FIT_CENTER);diagram.setContentDescription("Символ улья, не карта активных агентов");content.addView(diagram,new LinearLayout.LayoutParams(-1,dp(160)));}
        return state;
    }
    private void selectPage(int index){currentPage=Math.max(0,Math.min(index,screens.size()-1));for(int i=0;i<screens.size();i++){screens.get(i).setVisibility(i==currentPage?View.VISIBLE:View.GONE);tabs.get(i).setTextColor(i==currentPage?0xffc4b5fd:0xffa5b4cf);tabs.get(i).setSelected(i==currentPage);}}
    private void showReport(String report){nativeStatus.setText(report);modulesState.setText(report);String core="Core: состояние недоступно",hive="Hive: состояние недоступно",agents="Количество неизвестно";if(report!=null)for(String line:report.split("\\n")){if(line.startsWith("Core"))core=line;if(line.startsWith("Hive:"))hive=line;if(line.startsWith("Hive city agents:"))agents="Агенты мира: "+line.substring(line.indexOf(':')+1).trim();}homeState.setText(core);hiveState.setText(hive);agentsState.setText(agents);}
    private void checkUpdates() {
        check.setEnabled(false); download.setEnabled(false); asset = null; readyApk = null; download.setText("Скачать APK");
        status.setText("Проверка GitHub…");
        new Thread(() -> {
            String message; String candidate=null; long size=0; String digest="";
            try {
                JSONObject metadata;
                try {
                    metadata=new JSONObject(readText(REPO+"android-latest/latest.json",false));
                } catch(Exception directError) {
                    JSONObject release=new JSONObject(readText("https://api.github.com/repos/rkfsociety/EvoHime/releases/tags/android-latest",true));
                    if(release.optBoolean("draft") || release.optBoolean("prerelease")) throw new IOException("Unpublished release");
                    String v=release.getString("name").replace("EvoHime Android ","");
                    JSONArray assets=release.getJSONArray("assets");
                    metadata=new JSONObject().put("version",v);
                    for(int i=0;i<assets.length();i++) {
                        JSONObject asset=assets.getJSONObject(i);
                        if(asset.optString("name").equals("EvoHime-Android.apk")) {
                            metadata.put("size",asset.getLong("size")); metadata.put("digest",asset.getString("digest")); break;
                        }
                    }
                }
                String v=metadata.getString("version");
                if(!v.matches("[0-9]+\\.[0-9]+\\.[0-9]+")) throw new IOException("Invalid update version");
                if(version(v)>version(BuildConfig.VERSION_NAME)) {
                    size=metadata.getLong("size"); digest=metadata.getString("digest");
                    if(size<=0 || size>536870912L || !digest.matches("sha256:[0-9a-fA-F]{64}")) throw new IOException("Invalid update metadata");
                    candidate=REPO+"android-latest/EvoHime-Android.apk";
                    message="Доступно обновление: "+v;
                } else message="Обновлений нет";
            } catch(Exception e) { candidate=null; message="Ошибка проверки: "+e.getMessage(); }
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
