package com.evohime.android;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import org.junit.Test;
import static org.junit.Assert.*;

public class HiveJobServiceTest {
    @Test public void networkConstrainedJobsDeclareRequiredPermission() throws Exception {
        Path manifest=null;
        for(String root:new String[]{"src/main","app/src/main","android/app/src/main"}){
            Path candidate=Paths.get(root,"AndroidManifest.xml");
            if(Files.isRegularFile(candidate)){manifest=candidate;break;}
        }
        assertNotNull("AndroidManifest.xml must be available",manifest);
        String xml=new String(Files.readAllBytes(manifest),StandardCharsets.UTF_8);
        assertTrue(xml.contains("android:name=\"android.permission.ACCESS_NETWORK_STATE\""));
        assertTrue(xml.contains("android:name=\"android.permission.RECEIVE_BOOT_COMPLETED\""));
    }
    @Test public void anIncompleteOrMalformedSnapshotIsNeverEvidenceToCancelWakeups()throws Exception{
        org.json.JSONObject view=new org.json.JSONObject().put("schedules",new org.json.JSONArray());
        assertEquals(-1,HiveJobService.enabledScheduleCount(view));
        view.put("enabled_schedule_count",0);
        assertEquals(0,HiveJobService.enabledScheduleCount(view));
        org.json.JSONObject damaged=new org.json.JSONObject().put("id","schedule-1").put("enabled",true).put("definition",org.json.JSONObject.NULL);
        view.put("schedules",new org.json.JSONArray().put(damaged)).put("enabled_schedule_count",1);
        assertEquals(1,HiveJobService.enabledScheduleCount(view));
        view.put("enabled_schedule_count",0);assertEquals(-1,HiveJobService.enabledScheduleCount(view));
        view.put("enabled_schedule_count",1).put("schedules",new org.json.JSONArray().put(damaged).put(damaged));
        assertEquals(-1,HiveJobService.enabledScheduleCount(view));
    }
    @Test public void dashboardRenderingCannotChangeWakeups()throws Exception{
        Path source=null;
        for(String root:new String[]{"src/main","app/src/main","android/app/src/main"}){
            Path candidate=Paths.get(root,"java","com","evohime","android","MainActivity.java");
            if(Files.isRegularFile(candidate)){source=candidate;break;}
        }
        assertNotNull(source);
        String code=new String(Files.readAllBytes(source),StandardCharsets.UTF_8);
        int start=code.indexOf("private void renderTasks("),end=code.indexOf("private void addTaskScheduleControls(",start);
        assertTrue(start>=0&&end>start);
        String renderer=code.substring(start,end);
        assertFalse(renderer.contains("HiveJobService.schedule("));
        assertFalse(renderer.contains("HiveJobService.cancelWakeups("));
        assertFalse(renderer.contains("hive_wakeups"));
        assertFalse(renderer.contains("hiveRequest(\"enable\""));
        assertFalse(renderer.contains("hiveRequest(\"delete\""));
        int hiveStart=code.indexOf("private TextView screen("),hiveEnd=code.indexOf("private void addTasksPage(",hiveStart);
        assertTrue(hiveStart>=0&&hiveEnd>hiveStart);
        String hive=code.substring(hiveStart,hiveEnd);
        assertFalse(hive.contains("createHiveSchedule("));
        assertFalse(hive.contains("hiveScheduleRows"));
        assertFalse(code.contains("refreshHiveDashboard("));
        int tasks=code.indexOf("private void addTasksPage("),refresh=code.indexOf("private void refreshTasks(",tasks);
        assertTrue(tasks>=0&&refresh>tasks);
        assertTrue(code.substring(tasks,refresh).contains("createHiveSchedule()"));
    }
    @Test public void credentialChangesRequireCompleteExactProviderScheduleInventory()throws Exception{
        org.json.JSONObject view=new org.json.JSONObject().put("schedules",new org.json.JSONArray()).put("enabled_schedule_count",0);
        assertFalse(HiveJobService.providerScheduleBlocks(view,RouterProvider.ROUTMY));
        org.json.JSONObject rout=new org.json.JSONObject().put("id","rout-1").put("enabled",true)
            .put("definition",new org.json.JSONObject().put("provider","routmy"));
        view.put("schedules",new org.json.JSONArray().put(rout)).put("enabled_schedule_count",1);
        assertTrue(HiveJobService.providerScheduleBlocks(view,RouterProvider.ROUTMY));
        assertFalse(HiveJobService.providerScheduleBlocks(view,RouterProvider.DEEPSEEK));
        rout.put("enabled",false);view.put("enabled_schedule_count",0);
        assertFalse(HiveJobService.providerScheduleBlocks(view,RouterProvider.ROUTMY));
        rout.put("enabled",true).put("definition",org.json.JSONObject.NULL);view.put("enabled_schedule_count",1);
        assertTrue(HiveJobService.providerScheduleBlocks(view,RouterProvider.DEEPSEEK));
        org.json.JSONArray capped=new org.json.JSONArray();
        for(int i=0;i<256;i++)capped.put(new org.json.JSONObject().put("id","s-"+i).put("enabled",false));
        view.put("schedules",capped).put("enabled_schedule_count",0);
        assertTrue(HiveJobService.providerScheduleBlocks(view,RouterProvider.ROUTMY));
    }
    @Test public void refusedBackgroundJobCannotCrashActivity(){
        assertFalse(HiveJobService.scheduleWithGuard(()->{throw new SecurityException("platform denial");}));
        assertFalse(HiveJobService.scheduleWithGuard(()->{throw new IllegalStateException("scheduler unavailable");}));
        assertFalse(HiveJobService.scheduleWithGuard(()->false));
        assertTrue(HiveJobService.scheduleWithGuard(()->true));
    }
}
