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

/** Android supplies wake-ups; Core owns schedule, claims and durable outcomes. */
public final class HiveJobService extends JobService {
    private static final int PERIODIC=48120, NOW=48121;
    private static volatile String currentRun="",currentSchedule="";
    private static final AtomicBoolean running=new AtomicBoolean();
    private int activeJob=-1;
    private volatile boolean stopped;
    private Thread worker;

    static boolean schedule(Context context,boolean immediate){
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
    static void cancelWakeups(Context context){
        JobScheduler scheduler=context.getSystemService(JobScheduler.class);
        if(scheduler!=null){scheduler.cancel(PERIODIC);scheduler.cancel(NOW);}
    }
    static void stopSchedule(String id){
        String run=currentRun;
        if(id.equals(currentSchedule)&&!run.isEmpty())NativeBridge.stopBackground(run);
    }
    static JSONObject request(Context context,String action,JSONObject payload)throws Exception{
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
            try{
                JSONArray pending=due(this);
                for(int i=0;i<pending.length()&&!stopped;i++){
                    JSONObject entry=pending.getJSONObject(i),def=entry.getJSONObject("definition");
                    String run=entry.getString("run");
                    currentSchedule=runSchedule(run);currentRun=run;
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
                    NativeBridge.backgroundRun(getFilesDir().getAbsolutePath(),run,provider,key,token,scope);
                    currentRun="";currentSchedule="";
                    // A wake-up has a bounded execution window. Remaining runs wait for the next wake-up.
                    break;
                }
            }catch(Exception|LinkageError ignored){
                DiagnosticLog.record(DiagnosticLog.Event.BACKGROUND_UNAVAILABLE,3);
            }finally{
                currentRun="";currentSchedule="";running.set(false);
                if(!stopped)jobFinished(params,false);
            }
        },"eva-hive-job");
        worker.start();
        return true;
    }
    // Schedule ID is the definition ID encoded in the durable run ID.
    private static String runSchedule(String run){
        String prefix="schedule:";
        if(!run.startsWith(prefix))return "";
        int end=run.indexOf(':',prefix.length());
        return end<0?"":run.substring(prefix.length(),end);
    }
    @Override public boolean onStopJob(JobParameters params){
        if(params.getJobId()!=activeJob)return false;
        stopped=true;
        String run=currentRun;
        if(!run.isEmpty())NativeBridge.stopBackground(run);
        return false;
    }
}
