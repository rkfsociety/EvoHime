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
    private static String chatId(int n){return String.format(java.util.Locale.ROOT,"android-chat-00000000-0000-4000-8000-%012d",n);}
    @Test public void chatModesDefaultToIndependentFutureRunsAndKeepExactTargets() throws Exception {
        assertEquals(HiveTaskHistory.HISTORY_ONLY,HiveTaskHistory.chatMode(new JSONObject())); // absent is legacy evidence, not a linked run
        assertEquals(HiveTaskHistory.NEW_PER_RUN,HiveTaskHistory.selectedChatMode(0));
        assertEquals(HiveTaskHistory.SHARED,HiveTaskHistory.selectedChatMode(1));
        assertEquals("",HiveTaskHistory.selectedChatMode(-1));
        JSONObject sharedDef=new JSONObject().put("project","p").put("chat_mode","shared");
        JSONObject perRunDef=new JSONObject().put("project","p").put("chat_mode","new_per_run");
        JSONObject schedule=new JSONObject().put("id","s").put("definition",sharedDef).put("shared_chat_id",chatId(1)).put("chat_mode_epoch",2);
        HiveTaskHistory.Group group=new HiveTaskHistory.Group(schedule);
        JSONObject oldShared=new JSONObject().put("id","r1").put("definition",sharedDef).put("chat_mode","shared").put("chat_mode_epoch",2).put("chat_id",chatId(1)).put("chat_turn_id","turn-1");
        JSONObject currentPerRun=new JSONObject().put("id","r2").put("definition",perRunDef).put("chat_mode","new_per_run").put("chat_mode_epoch",3).put("chat_id",chatId(2)).put("chat_turn_id","turn-2");
        group.runs.add(currentPerRun);group.runs.add(oldShared);
        HiveTaskHistory.ChatTarget target=HiveTaskHistory.preferredChat(group);
        assertEquals(chatId(1),target.id);assertEquals("turn-1",target.turn);assertEquals("p",target.project);
        schedule.put("definition",perRunDef).put("chat_mode_epoch",3);
        target=HiveTaskHistory.preferredChat(group);
        assertEquals(chatId(2),target.id);assertEquals("turn-2",target.turn);
        group.runs.remove(0);
        assertNull(HiveTaskHistory.preferredChat(group)); // no reused old shared chat
        schedule.put("definition",sharedDef).remove("shared_chat_id");
        assertNull(HiveTaskHistory.preferredChat(group)); // no invented chat before its first run
        assertEquals("",HiveTaskHistory.runChatId(new JSONObject().put("chat_id","legacy-id")));
    }
    @Test public void onlyAuthoritativeManagedDescriptorsAreAccepted() throws Exception {
        JSONObject good=new JSONObject().put("chat_id",chatId(1)).put("project","p").put("title","Actual task").put("updated_at_ms",100).put("latest_turn_id","turn-1");
        JSONObject conflict=new JSONObject(good.toString()).put("project","other");
        JSONArray rows=new JSONArray().put(good).put(conflict)
            .put(new JSONObject(good.toString()).put("chat_id",chatId(2)).put("updated_at_ms",0))
            .put(new JSONObject(good.toString()).put("chat_id",ChatCatalog.PERSONAL_CHAT_ID))
            .put(new JSONObject(good.toString()).put("chat_id",chatId(3)).put("latest_turn_id","private text"));
        List<HiveTaskHistory.ScheduledChat> parsed=HiveTaskHistory.scheduledChats(new JSONObject().put("scheduled_chats",rows));
        assertEquals(1,parsed.size());assertEquals(chatId(3),parsed.get(0).id);assertEquals("",parsed.get(0).turn);
        assertEquals(100L,parsed.get(0).updatedAt);
        assertTrue(HiveTaskHistory.scheduledChats(new JSONObject()).isEmpty());
    }
    @Test public void directLinkArrivingDuringUnchangedQuietHistoryConsumesExactAnchor(){
        // Async poll starts with no anchor. The owner opens a different turn
        // in the same shared chat before the unchanged reply returns.
        assertEquals(HiveTaskHistory.HistoryReuse.KEEP,HiveTaskHistory.historyReuse(true,true,true,""));
        assertEquals(HiveTaskHistory.HistoryReuse.OPEN_ANCHOR,HiveTaskHistory.historyReuse(true,true,true,"hive-run-new-turn"));
        // Once consumed, subsequent identical polls must not jump again.
        assertEquals(HiveTaskHistory.HistoryReuse.KEEP,HiveTaskHistory.historyReuse(true,true,true,""));
        assertEquals(HiveTaskHistory.HistoryReuse.REBUILD,HiveTaskHistory.historyReuse(true,true,false,"hive-run-new-turn"));
        assertEquals(HiveTaskHistory.HistoryReuse.REBUILD,HiveTaskHistory.historyReuse(true,false,true,"hive-run-new-turn"));
        assertEquals(HiveTaskHistory.HistoryReuse.REBUILD,HiveTaskHistory.historyReuse(false,true,true,"hive-run-new-turn"));
    }
    @Test public void runningManagedChatRefreshesWithoutInventingTimestamp() throws Exception {
        JSONObject row=new JSONObject().put("chat_id",chatId(1)).put("project","p").put("title","Task").put("updated_at_ms",100).put("running",true);
        HiveTaskHistory.ScheduledChat active=HiveTaskHistory.scheduledChats(new JSONObject().put("scheduled_chats",new JSONArray().put(row))).get(0);
        assertTrue(active.running);assertEquals(100L,active.updatedAt);
        assertTrue(active.shouldRefresh(100,true,true,true));
        assertTrue(active.shouldRefresh(100,false,true,true)); // just started, timestamp unchanged
        assertFalse(active.shouldRefresh(100,true,false,true));
        assertFalse(active.shouldRefresh(101,true,true,true)); // stale descriptor
        row.put("running",false);
        HiveTaskHistory.ScheduledChat inactive=HiveTaskHistory.scheduledChats(new JSONObject().put("scheduled_chats",new JSONArray().put(row))).get(0);
        assertFalse(inactive.running);
        assertFalse(inactive.shouldRefresh(100,false,true,true)); // no needless idle poll
        assertTrue(inactive.shouldRefresh(100,true,true,true)); // terminal transition, same timestamp
        assertTrue(inactive.shouldRefresh(99,false,true,true)); // fresh completed run
        assertTrue(inactive.shouldRefresh(100,false,true,false)); // retry failed read when visible
        assertFalse(inactive.shouldRefresh(99,false,false,true)); // hidden chat
        row.put("running","true");
        assertFalse(HiveTaskHistory.scheduledChats(new JSONObject().put("scheduled_chats",new JSONArray().put(row))).get(0).running);
        JSONObject contradictory=new JSONObject(row.toString()).put("running",true);
        assertTrue(HiveTaskHistory.scheduledChats(new JSONObject().put("scheduled_chats",new JSONArray().put(row).put(contradictory))).isEmpty());
    }
    @Test public void knownNoEffectStopIsNotGenericUnknown() throws Exception {
        JSONObject run=new JSONObject().put("activity",new JSONObject().put("stop_reason","no_effect"));
        assertTrue(HiveTaskHistory.stopReason(run,false).contains("нет подтверждённого прогресса"));
        assertTrue(HiveTaskHistory.errorDescription("task_no_effect_stop",true).contains("no verified progress"));
    }
    @Test public void modeRoundTripDoesNotReusePreviousEpochWithoutAnInterveningRun() throws Exception {
        JSONObject perRun=new JSONObject().put("project","p").put("chat_mode","new_per_run");
        JSONObject shared=new JSONObject().put("project","p").put("chat_mode","shared");
        JSONObject schedule=new JSONObject().put("id","s").put("definition",perRun).put("chat_mode_epoch",1);
        HiveTaskHistory.Group group=new HiveTaskHistory.Group(schedule);
        JSONObject old=new JSONObject().put("id","old").put("definition",perRun).put("chat_mode","new_per_run").put("chat_mode_epoch",1).put("chat_id",chatId(1)).put("chat_turn_id","turn-old");
        group.runs.add(old);
        assertEquals(chatId(1),HiveTaskHistory.preferredChat(group).id);
        schedule.put("definition",shared).put("chat_mode_epoch",2);
        assertNull(HiveTaskHistory.preferredChat(group));
        // No shared occurrence ran. Matching old mode must not be sufficient.
        schedule.put("definition",perRun).put("chat_mode_epoch",3);
        assertNull(HiveTaskHistory.preferredChat(group));
        JSONObject fresh=new JSONObject().put("id","fresh").put("definition",perRun).put("chat_mode","new_per_run").put("chat_mode_epoch",3).put("chat_id",chatId(2)).put("chat_turn_id","turn-fresh");
        group.runs.add(0,fresh);
        assertEquals("turn-fresh",HiveTaskHistory.preferredChat(group).turn);
        schedule.remove("chat_mode_epoch");
        assertNull(HiveTaskHistory.preferredChat(group)); // no backend proof, no guess
        // Initial epoch zero is explicit in the current backend, not legacy.
        schedule.put("chat_mode_epoch",0);fresh.put("chat_mode_epoch",0);
        assertEquals(chatId(2),HiveTaskHistory.preferredChat(group).id);
        fresh.put("chat_mode_epoch","0");assertNull(HiveTaskHistory.preferredChat(group));
        fresh.put("chat_mode_epoch",0.5);assertNull(HiveTaskHistory.preferredChat(group));
        fresh.put("chat_mode_epoch",JSONObject.NULL);
        assertNull(HiveTaskHistory.preferredChat(group));
    }
    @Test public void exactPreflightReasonsAreBilingualAndNotGeneric() throws Exception {
        for(String code:new String[]{"unpublished_no_effect","preflight_ci_pending","preflight_ci_untriggered","preflight_ci_inconclusive","preflight_ci_unknown",
            "preflight_unchanged_blocked","provider_cooldown","previous_publication_unverified","preflight_repair_evidence_unavailable","github_repair_basis_changed","github_repair_basis_unavailable","task_no_effect_stop","task_stalled_stop"}){
            JSONObject run=new JSONObject().put("outcome",new JSONObject().put("error",code));
            for(boolean en:new boolean[]{false,true}){
                String reason=HiveTaskHistory.stopReason(run,en);
                assertFalse(code,reason.isEmpty());assertEquals(code,reason,HiveTaskHistory.errorDescription(code,en));
                assertFalse(reason.contains(code));assertFalse(reason.contains("точная причина"));assertFalse(reason.contains("precise cause"));
            }
        }
        JSONObject run=new JSONObject().put("outcome",new JSONObject().put("error","unpublished_no_effect"))
            .put("activity",new JSONObject().put("stop_reason","no_effect"));
        assertTrue(HiveTaskHistory.stopReason(run,false).contains("не опубликованы"));
        assertTrue(HiveTaskHistory.stopReason(run,true).contains("no changes were published"));
    }
}
