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
    private static volatile String currentRun="",currentCredentialProvider="";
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
    /** A truncated/inconsistent schedule projection cannot prove the account is unused. */
    static boolean providerScheduleBlocks(JSONObject view,RouterProvider provider){
        if(provider==null||enabledScheduleCount(view)<0)return true;
        JSONArray rows=view.optJSONArray("schedules");
        if(rows==null||rows.length()>=256)return true;
        for(int i=0;i<rows.length();i++){
            JSONObject row=rows.optJSONObject(i);
            if(row==null||!row.optBoolean("enabled"))continue;
            JSONObject definition=row.optJSONObject("definition");
            if(definition==null||!(definition.opt("provider") instanceof String))return true;
            String id=definition.optString("provider","");
            RouterProvider observed=RouterProvider.fromId(id);
            if(!observed.id.equals(id)||observed==provider)return true;
        }
        return false;
    }
    interface CredentialEdit{void run()throws Exception;}
    /** Serialize active-key changes with schedule creation/enable and worker admission. */
    static boolean mutateActiveCredential(Context context,RouterProvider provider,CredentialEdit edit)throws Exception{
        synchronized(scheduleLock){
            if(running.get()&&(currentCredentialProvider.isEmpty()||currentCredentialProvider.equals(provider.id)))
                return false;
            JSONObject view;
            try{view=rawRequest(context,"list",new JSONObject());}
            catch(Exception|LinkageError unavailable){return false;}
            if(providerScheduleBlocks(view,provider))return false;
            edit.run();return true;
        }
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
                JSONObject command=payload;
                if("create".equals(action)){
                    // Java-only exact key witness: never serialize it into the
                    // Core recurring task definition or send a credential value.
                    String id=payload.getString("provider");
                    RouterProvider provider=RouterProvider.fromId(id);
                    ProviderKeys.CredentialRef credential=new ProviderKeys.CredentialRef(
                        provider,payload.getString("_credential_slot"),payload.getString("_credential_revision"));
                    if(!provider.id.equals(id)||!ProviderKeys.current(context,credential))
                        throw new IllegalStateException("Ключ изменился. Выберите модель и ключ заново.");
                    command=new JSONObject(payload.toString());
                    command.remove("_credential_slot");command.remove("_credential_revision");
                }
                if("enable".equals(action)&&payload.optBoolean("enabled")){
                    JSONObject view=rawRequest(context,"list",new JSONObject());
                    JSONArray rows=view.optJSONArray("schedules");
                    RouterProvider route=null;
                    if(enabledScheduleCount(view)<0||rows==null||rows.length()>=256)
                        throw new IllegalStateException("Не удалось проверить задачу.");
                    for(int i=0;i<rows.length();i++){
                        JSONObject row=rows.getJSONObject(i);
                        if(!payload.getString("id").equals(row.getString("id")))continue;
                        JSONObject definition=row.optJSONObject("definition");
                        if(definition==null)break;
                        String id=definition.getString("provider");RouterProvider candidate=RouterProvider.fromId(id);
                        if(candidate.id.equals(id))route=candidate;
                        break;
                    }
                    if(route==null||ProviderKeys.capture(context,route)==null)
                        throw new IllegalStateException("Сначала выберите активный ключ провайдера.");
                }
                JSONObject result="reconcile_wakeups".equals(action)?new JSONObject():rawRequest(context,action,command);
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
        synchronized(scheduleLock){
            if(!running.compareAndSet(false,true))return false;
            activeJob=params.getJobId();stopped=false;
        }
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
                        synchronized(scheduleLock){
                            currentCredentialProvider=route.id;
                            ProviderKeys.CredentialRef credential=ProviderKeys.capture(this,route);
                            key=ProviderKeys.loadExact(this,credential);
                        }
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
                    currentRun="";currentCredentialProvider="";
                    // One bounded occurrence per wake. A successful dispatch can request another OS wake for already-due work.
                    break;
                }
            }catch(Exception|LinkageError ignored){
                DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_UNAVAILABLE,3);
            }finally{
                currentRun="";currentCredentialProvider="";running.set(false);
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
