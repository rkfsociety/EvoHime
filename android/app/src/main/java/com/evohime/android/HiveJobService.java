package com.evohime.android;

import android.app.job.JobInfo;
import android.app.job.JobParameters;
import android.app.job.JobScheduler;
import android.app.job.JobService;
import android.content.ComponentName;
import android.content.Context;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.BooleanSupplier;

/** Android supplies wake-ups; Core owns schedule, claims and durable outcomes. */
public final class HiveJobService extends JobService {
    private static final int PERIODIC=48120, NOW=48121;
    private static volatile String currentRun="";
    private static final AtomicBoolean running=new AtomicBoolean();
    private static final Object scheduleLock=new Object();
    private int activeJob=-1;
    private volatile boolean stopped;
    private Thread worker;

    private static boolean schedule(Context context,boolean immediate){
        return scheduleWithGuard(()->scheduleJobs(context,immediate));
    }
    // A platform denial must never escape into Activity rendering or a job callback.
    static boolean scheduleWithGuard(BooleanSupplier operation){
        try{
            boolean ok=operation.getAsBoolean();
            if(!ok)DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_UNAVAILABLE,7);
            return ok;
        }catch(RuntimeException refused){
            DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_UNAVAILABLE,8);
            return false;
        }
    }
    private static boolean scheduleJobs(Context context,boolean immediate){
        JobScheduler scheduler=context.getSystemService(JobScheduler.class);
        if(scheduler==null)return false;
        ComponentName service=new ComponentName(context,HiveJobService.class);
        JobInfo periodic=new JobInfo.Builder(PERIODIC,service).setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
            .setPersisted(true).setPeriodic(15*60*1000L).build();
        boolean ok=scheduler.getPendingJob(PERIODIC)!=null || scheduler.schedule(periodic)==JobScheduler.RESULT_SUCCESS;
        if(immediate){
            JobInfo once=new JobInfo.Builder(NOW,service).setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setMinimumLatency(0).build();
            ok=(scheduler.getPendingJob(NOW)!=null || scheduler.schedule(once)==JobScheduler.RESULT_SUCCESS)&&ok;
        }
        return ok;
    }
    // Only confirmed durable schedule state can change OS wakeups. Mutations
    // and reconciliation share this lock; a delayed UI read is never a command.
    static boolean syncWakeups(Context context,boolean immediate){
        synchronized(scheduleLock){return reconcileWakeups(context,immediate);}
    }
    static int enabledScheduleCount(JSONObject view){
        JSONArray rows=view==null?null:view.optJSONArray("schedules");
        if(rows==null)return -1;
        Object declared=view.opt("enabled_schedule_count");
        if(!(declared instanceof Number))return -1;
        int count=((Number)declared).intValue(),actual=0;
        if(count<0||count>rows.length()||((Number)declared).doubleValue()!=count)return -1;
        java.util.HashSet<String> ids=new java.util.HashSet<>();
        for(int i=0;i<rows.length();i++){
            JSONObject row=rows.optJSONObject(i);
            if(row==null||!(row.opt("id") instanceof String)||row.optString("id","").isEmpty()||!ids.add(row.optString("id"))||!(row.opt("enabled") instanceof Boolean))return -1;
            if(row.optBoolean("enabled"))actual++;
        }
        return actual==count?count:-1;
    }
    private static boolean reconcileWakeups(Context context,boolean immediate){
        try{
            int enabled=enabledScheduleCount(rawRequest(context,"list",new JSONObject()));
            // An unavailable or malformed snapshot must never cancel wakeups.
            if(enabled<0)return false;
            return enabled>0?schedule(context,immediate):cancelWakeups(context);
        }catch(Exception|LinkageError ignored){
            DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_UNAVAILABLE,5);
            return false;
        }
    }
    private static boolean cancelWakeups(Context context){
        try{
            JobScheduler scheduler=context.getSystemService(JobScheduler.class);
            if(scheduler==null)return false;
            scheduler.cancel(PERIODIC);scheduler.cancel(NOW);
            return true;
        }catch(RuntimeException refused){
            DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_UNAVAILABLE,9);
            return false;
        }
    }
    private static Boolean wakeupsRegistered(Context context){
        try{
            JobScheduler scheduler=context.getSystemService(JobScheduler.class);
            return scheduler==null?null:scheduler.getPendingJob(PERIODIC)!=null;
        }catch(RuntimeException unavailable){return null;}
    }
    static JSONObject request(Context context,String action,JSONObject payload)throws Exception{
        if("create".equals(action)||"enable".equals(action)||"delete".equals(action)||"reconcile_wakeups".equals(action)){
            synchronized(scheduleLock){
                JSONObject result="reconcile_wakeups".equals(action)?new JSONObject():rawRequest(context,action,payload);
                boolean immediate="create".equals(action)||"reconcile_wakeups".equals(action)||("enable".equals(action)&&payload.optBoolean("enabled"));
                return result.put("wakeups_scheduled",reconcileWakeups(context,immediate));
            }
        }
        JSONObject result=rawRequest(context,action,payload);
        if("list".equals(action)){
            Boolean registered=wakeupsRegistered(context);
            if(registered!=null)result.put("wakeups_registered",registered);
        }
        return result;
    }
    private static JSONObject rawRequest(Context context,String action,JSONObject payload)throws Exception{
        String raw=NativeBridge.backgroundRequest(context.getFilesDir().getAbsolutePath(),action,payload.toString());
        if(raw==null||!raw.startsWith("OK\n"))throw new IllegalStateException(raw==null?"Ядро недоступно":raw.substring(Math.min(4,raw.length())));
        return new JSONObject(raw.substring(3));
    }
    private static JSONArray due(Context context)throws Exception{
        String raw=NativeBridge.backgroundRequest(context.getFilesDir().getAbsolutePath(),"due","{}");
        if(raw==null||!raw.startsWith("OK\n"))throw new IllegalStateException("Ядро недоступно");
        return new JSONArray(raw.substring(3));
    }
    @Override public boolean onStartJob(JobParameters params){
        // A periodic and an immediate wake can overlap. Core also fences every claim.
        if(!running.compareAndSet(false,true))return false;
        activeJob=params.getJobId();stopped=false;
        worker=new Thread(()->{
            boolean more=false;
            try{
                // JobScheduler may start a fresh process without MainActivity.
                DiagnosticLog.initialize(getApplicationContext());
                if(!NativeBridge.initialize(getApplicationContext())){
                    DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_UNAVAILABLE,6);return;
                }
                JSONArray pending=due(this);
                for(int i=0;i<pending.length()&&!stopped;i++){
                    JSONObject entry=pending.getJSONObject(i),def=entry.getJSONObject("definition");
                    String run=entry.getString("run");
                    currentRun=run;
                    String provider=def.getString("provider"),key="",token="",scope="";
                    try{
                        android.content.SharedPreferences prefs=getSharedPreferences(MainActivity.class.getSimpleName(),0);
                        ChatCatalog catalog=new ChatCatalog(prefs);
                        String sync=NativeBridge.moduleRequest(getFilesDir().getAbsolutePath(),"syncProjects","",catalog.hiveProjectsJson());
                        if(sync==null||!sync.startsWith("OK\n"))throw new IllegalStateException("Проект недоступен");
                        ChatCatalog.Item project=catalog.project(def.getString("project"));
                        if(project==null)throw new IllegalStateException("Проект удалён");
                        RouterProvider route=RouterProvider.fromId(provider);
                        if(!route.id.equals(provider))throw new IllegalStateException("Провайдер изменён");
                        key=ProviderSecret.load(this,route);
                        String session=def.optString("github_session","");
                        if(!session.isEmpty()){
                            if(!prefs.getBoolean("use_github_account",false)
                                ||!project.repository.equals(def.getString("repository"))
                                ||!project.branch.equals(def.getString("branch"))
                                ||project.githubAccountId==0)throw new IllegalStateException("Доступ GitHub изменён");
                            GithubAccount account=GithubAccount.require(this,session);
                            org.json.JSONObject identity=new org.json.JSONObject(account.scope);
                            if(identity.getLong("id")!=project.githubAccountId)throw new IllegalStateException("Аккаунт изменён");
                            token=account.token;scope=account.scopeFor(project.repository,project.branch);
                        }
                    }catch(Exception unavailable){provider="";key="";token="";scope="";}
                    if(stopped)break;
                    String result=NativeBridge.backgroundRun(getFilesDir().getAbsolutePath(),run,provider,key,token,scope);
                    if(result==null||!result.startsWith("OK\n"))DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_UNAVAILABLE,4);
                    else more=i+1<pending.length();
                    currentRun="";
                    // One bounded occurrence per wake. A successful dispatch can request another OS wake for already-due work.
                    break;
                }
            }catch(Exception|LinkageError ignored){
                DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_UNAVAILABLE,3);
            }finally{
                currentRun="";running.set(false);
                if(!stopped){
                    jobFinished(params,false);
                    syncWakeups(getApplicationContext(),more);
                }
            }
        },"eva-hive-job");
        worker.start();
        return true;
    }
    @Override public boolean onStopJob(JobParameters params){
        if(params.getJobId()!=activeJob)return false;
        stopped=true;
        String run=currentRun;
        if(!run.isEmpty())NativeBridge.stopBackground(run);
        // The current occurrence is cancelled, not replayed. Let Android wake
        // the durable scheduler again when its constraints allow.
        return true;
    }
}
