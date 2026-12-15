package com.evohime.android;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;

/** Quiet, private task results. The chat journal remains authoritative. */
final class EvaTaskNotice {
    static final String ACTION="com.evohime.android.OPEN_TASK_NOTICE", EXTRA_CHAT="chat";
    private static final String CHANNEL="eva_task_results";
    enum Kind {
        REPLY("Ева ответила","Ответ или вопрос доступен в чате."),
        REVIEW("Еве нужно ваше решение","Проверьте подготовленные изменения в чате."),
        PUBLISHED("Ева завершила публикацию","Изменения отправлены. Результат доступен в чате."),
        ATTENTION("Еве требуется внимание","Откройте чат, чтобы проверить результат или продолжить работу.");
        final String title,body;
        Kind(String title,String body){this.title=title;this.body=body;}
    }
    private EvaTaskNotice(){}
    static String tag(String chat,String turn){return "eva:"+chat+":"+turn;}
    static boolean belongsToChat(String tag,String chat){return tag!=null&&!chat.isEmpty()&&tag.startsWith("eva:"+chat+":");}
    static synchronized void post(Context context,String chat,String turn,Kind kind){
        if(chat.isEmpty()||turn.isEmpty())return;
        if(Build.VERSION.SDK_INT>=33&&context.checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                !=android.content.pm.PackageManager.PERMISSION_GRANTED)return;
        NotificationManager manager=context.getSystemService(NotificationManager.class);
        if(manager==null||!manager.areNotificationsEnabled())return;
        try{
            NotificationChannel channel=new NotificationChannel(CHANNEL,"Результаты работы Евы",NotificationManager.IMPORTANCE_LOW);
            channel.setDescription("Ответы, подтверждения и завершённые задачи без всплывающих окон.");
            channel.setShowBadge(true);manager.createNotificationChannel(channel);
            Intent open=new Intent(context,MainActivity.class).setAction(ACTION)
                .setData(new Uri.Builder().scheme("evohime-task").authority("chat").appendPath(chat).appendPath(turn).build())
                .putExtra(EXTRA_CHAT,chat).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP|Intent.FLAG_ACTIVITY_SINGLE_TOP);
            PendingIntent pending=PendingIntent.getActivity(context,0,open,PendingIntent.FLAG_UPDATE_CURRENT|PendingIntent.FLAG_IMMUTABLE);
            Notification notification=new Notification.Builder(context,CHANNEL)
                .setSmallIcon(R.drawable.ic_eva_notification).setContentTitle(kind.title).setContentText(kind.body)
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
