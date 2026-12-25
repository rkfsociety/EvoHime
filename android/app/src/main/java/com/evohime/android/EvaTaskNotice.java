package com.evohime.android;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.media.AudioAttributes;
import android.media.RingtoneManager;
import android.net.Uri;
import android.os.Build;

/** Private task results, optionally audible through a dedicated Android channel. The chat journal remains authoritative. */
final class EvaTaskNotice {
    static final String ACTION="com.evohime.android.OPEN_TASK_NOTICE", EXTRA_CHAT="chat";
    private static final String CHANNEL="eva_task_results", SOUND_CHANNEL="eva_task_results_sound_v1";
    private static final String SOUND_PREF="task_notice_sounds";
    enum Kind {
        REPLY("Ева ответила","Ответ или вопрос доступен в чате.","Eva replied","A reply or question is available in the chat."),
        REVIEW("Еве нужно ваше решение","Проверьте подготовленные изменения в чате.","Eva needs your decision","Review the prepared changes in the chat."),
        PUBLISHED("Ева завершила публикацию","Изменения отправлены. Результат доступен в чате.","Eva finished publishing","Changes were sent. The result is available in the chat."),
        ATTENTION("Еве требуется внимание","Откройте чат, чтобы проверить результат или продолжить работу.","Eva needs your attention","Open the chat to check the result or continue working.");
        final String title,body,titleEn,bodyEn;
        Kind(String title,String body,String titleEn,String bodyEn){this.title=title;this.body=body;this.titleEn=titleEn;this.bodyEn=bodyEn;}
        String title(boolean english){return english?titleEn:title;}
        String body(boolean english){return english?bodyEn:body;}
    }
    private EvaTaskNotice(){}

    static boolean soundsEnabled(Context context){
        // Activity.getPreferences() and background callbacks use the same local preferences.
        try{return context.getApplicationContext().getSharedPreferences("MainActivity",Context.MODE_PRIVATE).getBoolean(SOUND_PREF,false);}
        catch(ClassCastException ignored){return false;}
    }
    static synchronized void setSoundsEnabled(Context context,boolean enabled){
        context.getApplicationContext().getSharedPreferences("MainActivity",Context.MODE_PRIVATE).edit().putBoolean(SOUND_PREF,enabled).apply();
        if(!enabled)return;
        // Make the opt-in channel available in Android settings immediately, without posting a test notice.
        NotificationManager manager=context.getSystemService(NotificationManager.class);
        if(manager!=null)try{ensureChannel(manager,true);}
        catch(RuntimeException ignored){/* Android policy can deny channel creation. */}
    }
    /** A blocked legacy channel remains a global veto for these existing task notices. */
    static String channelFor(boolean requestedSound,boolean legacyBlocked){
        return legacyBlocked?null:requestedSound?SOUND_CHANNEL:CHANNEL;
    }
    private static boolean english(){return "en".equals(java.util.Locale.getDefault().getLanguage());}
    private static void ensureChannel(NotificationManager manager,boolean audible){
        String id=channelFor(audible,false);
        // Android owns the settings of an existing channel, including user-selected silence.
        if(manager.getNotificationChannel(id)!=null)return;
        boolean en=english();
        NotificationChannel channel=new NotificationChannel(id,audible?
            (en?"Eva task results with sound":"Результаты работы Евы со звуком"):
            (en?"Eva task results":"Результаты работы Евы"),
            audible?NotificationManager.IMPORTANCE_DEFAULT:NotificationManager.IMPORTANCE_LOW);
        channel.setDescription(audible?
            (en?"Replies, approvals and completed tasks with the system notification sound.":"Ответы, подтверждения и завершённые задачи с системным звуком уведомлений."):
            (en?"Replies, approvals and completed tasks without pop-ups.":"Ответы, подтверждения и завершённые задачи без всплывающих окон."));
        if(audible)channel.setSound(RingtoneManager.getDefaultUri(RingtoneManager.TYPE_NOTIFICATION),
            new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_NOTIFICATION).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build());
        channel.setShowBadge(true);
        manager.createNotificationChannel(channel);
    }
    static String tag(String chat,String turn){return "eva:"+chat+":"+turn;}
    static boolean belongsToChat(String tag,String chat){return tag!=null&&!chat.isEmpty()&&tag.startsWith("eva:"+chat+":");}
    static synchronized void post(Context context,String chat,String turn,Kind kind){
        if(chat.isEmpty()||turn.isEmpty())return;
        if(Build.VERSION.SDK_INT>=33&&context.checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                !=android.content.pm.PackageManager.PERMISSION_GRANTED)return;
        NotificationManager manager=context.getSystemService(NotificationManager.class);
        if(manager==null||!manager.areNotificationsEnabled())return;
        try{
            // Never replace an already configured quiet channel or bypass its blocked state.
            ensureChannel(manager,false);
            NotificationChannel legacy=manager.getNotificationChannel(CHANNEL);
            boolean audible=soundsEnabled(context);
            String channelId=channelFor(audible,legacy==null||legacy.getImportance()==NotificationManager.IMPORTANCE_NONE);
            if(channelId==null)return;
            if(audible)ensureChannel(manager,true);
            boolean en=english();
            Intent open=new Intent(context,MainActivity.class).setAction(ACTION)
                .setData(new Uri.Builder().scheme("evohime-task").authority("chat").appendPath(chat).appendPath(turn).build())
                .putExtra(EXTRA_CHAT,chat).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP|Intent.FLAG_ACTIVITY_SINGLE_TOP);
            PendingIntent pending=PendingIntent.getActivity(context,0,open,PendingIntent.FLAG_UPDATE_CURRENT|PendingIntent.FLAG_IMMUTABLE);
            Notification notification=new Notification.Builder(context,channelId)
                .setSmallIcon(R.drawable.ic_eva_notification).setContentTitle(kind.title(en)).setContentText(kind.body(en))
                .setVisibility(Notification.VISIBILITY_PRIVATE).setOnlyAlertOnce(true).setAutoCancel(true)
                .setContentIntent(pending).build();
            // A newer state supersedes earlier notices in the same conversation.
            for(android.service.notification.StatusBarNotification active:manager.getActiveNotifications()){
                if(active.getId()==1&&belongsToChat(active.getTag(),chat)&&!tag(chat,turn).equals(active.getTag()))
                    manager.cancel(active.getTag(),active.getId());
            }
            manager.notify(tag(chat,turn),1,notification);
        }catch(RuntimeException ignored){/* Notification denial must not alter task execution. */}
    }
    static synchronized void clearChat(Context context,String chat){
        if(chat.isEmpty())return;
        NotificationManager manager=context.getSystemService(NotificationManager.class);
        if(manager!=null)try{
            for(android.service.notification.StatusBarNotification active:manager.getActiveNotifications())
                if(active.getId()==1&&belongsToChat(active.getTag(),chat))manager.cancel(active.getTag(),active.getId());
        }catch(RuntimeException ignored){}
    }
    static synchronized void clear(Context context,String chat,String turn){
        NotificationManager manager=context.getSystemService(NotificationManager.class);
        if(manager!=null)try{manager.cancel(tag(chat,turn),1);}catch(RuntimeException ignored){}
    }
}
