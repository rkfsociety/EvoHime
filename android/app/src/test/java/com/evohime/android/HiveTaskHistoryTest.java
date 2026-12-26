package com.evohime.android;

import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.Test;
import java.util.List;
import static org.junit.Assert.*;

public class HiveTaskHistoryTest {
    private JSONObject schedule(String id,String title)throws Exception{
        return new JSONObject().put("id",id).put("enabled",true).put("definition",new JSONObject().put("task",title));
    }
    private JSONObject run(String id,String schedule,long start,long last,String title)throws Exception{
        JSONObject row=new JSONObject().put("id",id).put("schedule",schedule).put("started_at_ms",start).put("last_event_at_ms",last).put("state","completed");
        if(title!=null)row.put("definition",new JSONObject().put("task",title));
        return row;
    }
    @Test public void groupsRunsByExactScheduleAndSortsNewestFirst()throws Exception{
        JSONArray schedules=new JSONArray().put(schedule("a","Same name")).put(schedule("b","Same name"));
        JSONArray runs=new JSONArray().put(run("old","a",10,50,"A")).put(run("b-run","b",30,31,"B"))
            .put(run("new","a",40,41,"A")).put(run("old","b",99,100,"duplicate"));
        List<HiveTaskHistory.Group> groups=HiveTaskHistory.groups(schedules,runs);
        assertEquals(2,groups.size());assertEquals("new",groups.get(0).runs.get(0).getString("id"));
        assertEquals("old",groups.get(0).runs.get(1).getString("id"));
        assertEquals("b-run",groups.get(1).runs.get(0).getString("id"));
        assertEquals(1,groups.get(1).runs.size());
        assertTrue(HiveTaskHistory.exactRun(groups.get(0).runs.get(0),"new"));
        assertFalse(HiveTaskHistory.exactRun(groups.get(0).runs.get(0),"old"));
        assertFalse(HiveTaskHistory.exactRun(new JSONObject(),""));
    }
    @Test public void removedSchedulesRetainRunsAndLegacyWithoutDefinition()throws Exception{
        JSONArray runs=new JSONArray().put(run("legacy","gone",0,8,null))
            .put(run("recorded","gone",10,12,"Saved task"))
            .put(run("another","other",2,4,null))
            .put(run("unbound-a","",1,2,null)).put(run("unbound-b","",1,2,null));
        List<HiveTaskHistory.Group> groups=HiveTaskHistory.groups(new JSONArray(),runs);
        assertEquals(4,groups.size());assertNull(groups.get(0).schedule);
        assertEquals("recorded",groups.get(0).runs.get(0).getString("id"));
        assertEquals("legacy",groups.get(0).runs.get(1).getString("id"));
        assertEquals("Saved task",groups.get(0).definition().getString("task"));
        assertNull(groups.get(1).definition());
        assertEquals(1,groups.get(2).runs.size());assertEquals(1,groups.get(3).runs.size());
    }
    @Test public void damagedCurrentScheduleRemainsVisibleWithoutAssumingHistoricalDefinition()throws Exception{
        JSONObject schedule=new JSONObject().put("id","damaged").put("enabled",true).put("definition",JSONObject.NULL);
        JSONArray oldRuns=new JSONArray().put(run("old","damaged",5,6,"Historical task"));
        List<HiveTaskHistory.Group> groups=HiveTaskHistory.groups(new JSONArray().put(schedule),oldRuns);
        assertEquals(1,groups.size());assertEquals("damaged",groups.get(0).schedule.optString("id"));
        assertTrue(groups.get(0).schedule.optBoolean("enabled"));
        assertNull(groups.get(0).definition());assertEquals(1,groups.get(0).runs.size());
    }
    @Test public void liveActivityIsNotInferredForStoredOrTerminalRuns()throws Exception{
        JSONObject run=new JSONObject().put("id","run").put("state","running").put("activity",new JSONObject().put("events",new JSONArray()));
        assertFalse(HiveTaskHistory.liveActivity(run));
        run.put("activity_live",true);assertTrue(HiveTaskHistory.liveActivity(run));
        assertTrue(HiveTaskHistory.shouldPoll(true,true,"run",run));
        assertFalse(HiveTaskHistory.shouldPoll(false,true,"run",run));
        assertFalse(HiveTaskHistory.shouldPoll(true,false,"run",run));
        assertFalse(HiveTaskHistory.shouldPoll(true,true,"another",run));
        run.put("state","completed");assertFalse(HiveTaskHistory.liveActivity(run));
        assertFalse(HiveTaskHistory.shouldPoll(true,true,"run",run));
        run.put("state","running").put("activity",JSONObject.NULL);assertFalse(HiveTaskHistory.liveActivity(run));
    }
    @Test public void rateLimitHistoryShowsOnlyRecordedEvidence()throws Exception{
        assertTrue(HiveTaskHistory.errorDescription("Ошибка провайдера: provider_rate_limited",false).contains("частоту"));
        assertTrue(HiveTaskHistory.errorDescription("provider_quota_exhausted",true).contains("quota"));
        assertFalse(HiveTaskHistory.errorDescription("Ошибка провайдера: private-token",true).contains("private"));
        JSONObject event=new JSONObject().put("kind","diagnostic").put("reason","provider_rate_limited").put("http_status",429);
        assertTrue(HiveTaskHistory.activityLabel(event,true).contains("HTTP 429"));
        event.put("http_status",0);
        assertFalse(HiveTaskHistory.activityLabel(event,true).contains("HTTP"));
        assertTrue(HiveTaskHistory.activePhase("provider_wait",true).contains("rate limit"));
        JSONObject wait=new JSONObject().put("kind","diagnostic").put("reason","provider_rate_retry_wait_s").put("wait_seconds",60);
        assertTrue(HiveTaskHistory.activityLabel(wait,true).contains("60 s"));
        wait.put("wait_seconds",9999);
        assertFalse(HiveTaskHistory.activityLabel(wait,true).contains("9999"));
    }
    @Test public void presentationDoesNotClaimUnknownOrUnperformedPublication()throws Exception{
        assertEquals("Status unavailable",HiveTaskHistory.status("unrecognized_internal",true));
        assertEquals("Требуется внимание",HiveTaskHistory.status("blocked",false));
        assertTrue(HiveTaskHistory.errorDescription("publication_not_performed",true).contains("not performed"));
        assertFalse(HiveTaskHistory.errorDescription("private-internal-code",true).contains("private"));
        assertEquals("Tool completed · github_read_file",HiveTaskHistory.activityLabel(new JSONObject().put("kind","tool_ok").put("tool","github_read_file"),true));
        assertEquals("Tool failed",HiveTaskHistory.activityLabel(new JSONObject().put("kind","tool_error").put("tool","unsafe path"),true));
        assertTrue(HiveTaskHistory.activityLabel(new JSONObject().put("kind","diagnostic").put("reason","github_invalid_path"),true).contains("Invalid repository path"));
        assertFalse(HiveTaskHistory.activityLabel(new JSONObject().put("kind","diagnostic").put("reason","unknown_private"),true).contains("unknown_private"));
    }
}
