package com.evohime.android;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;

/**
 * Same-process foreground protection for user-initiated network workers.
 * Core and the existing durable chat journal remain authoritative.
 * Never restarts a task or inherits publication approval after process death.
 */
public final class EvaBackgroundService extends Service {
    private static final String CHANNEL="eva_active_work";
    private static final int NOTICE=7101;
    // Core turns have a three-hour absolute ceiling. The lock is also released
    // on completion, service timeout or service destruction, whichever comes first.
    private static final long WAKE_LIMIT=185*60*1000L;
    private static final Handler MAIN=new Handler(Looper.getMainLooper());
    private static final BackgroundWork WORK=new BackgroundWork();
    private static EvaBackgroundService instance;
    private static boolean requested;
    private PowerManager.WakeLock wakeLock;
    private final Runnable idleStop=()->{if(instance==this&&!WORK.hasWork())endForeground();};

    static boolean hasWork(){return WORK.hasWork();}

    /** Called on the main thread. The worker's completion is posted after its UI callbacks. */
    static void execute(Context context,Runnable work){
        Context app=context.getApplicationContext();
        BackgroundWork.Lease lease=WORK.begin();
        if(instance!=null){
            MAIN.removeCallbacks(instance.idleStop);
            instance.holdCpu();
        }else if(!requested){
            requested=true;
            try{app.startForegroundService(new Intent(app,EvaBackgroundService.class));}
            catch(RuntimeException denied){
                requested=false;
                DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_UNAVAILABLE,0);
            }
        }
        try{
            new Thread(()->{
                try{work.run();}
                finally{MAIN.post(()->complete(lease));}
            },"eva-network-work").start();
        }catch(RuntimeException|Error failure){
            complete(lease);
            throw failure;
        }
    }

    private static void complete(BackgroundWork.Lease lease){
        lease.close();
        if(instance!=null&&!WORK.hasWork()){
            instance.releaseCpu();
            MAIN.removeCallbacks(instance.idleStop);
            // Coalesce adjacent workers without keeping a wake lock during idle.
            MAIN.postDelayed(instance.idleStop,750);
        }
    }

    @Override public int onStartCommand(Intent intent,int flags,int startId){
        try{
            NotificationManager manager=getSystemService(NotificationManager.class);
            if(manager==null)throw new IllegalStateException("Notification manager unavailable");
            NotificationChannel channel=new NotificationChannel(CHANNEL,"Активная работа Евы",NotificationManager.IMPORTANCE_LOW);
            channel.setDescription("Показывается только при выполнении запросов или загрузок.");
            channel.setShowBadge(false);
            manager.createNotificationChannel(channel);
            Intent open=new Intent(this,MainActivity.class).setAction(Intent.ACTION_MAIN)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP|Intent.FLAG_ACTIVITY_SINGLE_TOP);
            PendingIntent pending=PendingIntent.getActivity(this,NOTICE,open,PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_UPDATE_CURRENT);
            Notification notification=new Notification.Builder(this,CHANNEL)
                .setSmallIcon(R.drawable.ic_eva_notification)
                .setContentTitle("Ева работает")
                .setContentText("Выполняется задача. Нажмите, чтобы открыть Еву.")
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setOngoing(true).setOnlyAlertOnce(true).setContentIntent(pending)
                .setCategory(Notification.CATEGORY_SERVICE).build();
            // Always promote, including when a very short worker already finished.
            startForeground(NOTICE,notification,ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
            instance=this;requested=true;
            DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_START,WORK.count());
            if(WORK.hasWork())holdCpu();else endForeground();
        }catch(RuntimeException denied){
            DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_UNAVAILABLE,1);
            endForeground();
        }
        return START_NOT_STICKY;
    }

    @SuppressWarnings("deprecation")
    private void holdCpu(){
        if(!WORK.hasWork())return;
        try{
            if(wakeLock==null){
                PowerManager power=getSystemService(PowerManager.class);
                if(power==null)return;
                wakeLock=power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK,"EvoHime:ActiveNetworkWork");
                wakeLock.setReferenceCounted(false);
            }
            // Refresh only when another actual worker begins.
            wakeLock.acquire(WAKE_LIMIT);
        }catch(RuntimeException denied){
            DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_UNAVAILABLE,2);
        }
    }

    private void releaseCpu(){
        if(wakeLock!=null&&wakeLock.isHeld())wakeLock.release();
    }

    private void endForeground(){
        MAIN.removeCallbacks(idleStop);
        releaseCpu();
        if(instance==this||instance==null){instance=null;requested=false;}
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }

    // Android 15 limits dataSync foreground-service time. Stop promptly; the
    // existing journal permits explicit recovery, not blind task replay.
    @Override public void onTimeout(int startId,int fgsType){
        DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_TIMEOUT,WORK.count());
        endForeground();
    }

    @Override public void onDestroy(){
        MAIN.removeCallbacks(idleStop);
        releaseCpu();
        if(instance==this){instance=null;requested=false;}
        DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_STOP,WORK.count());
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent){return null;}
}
