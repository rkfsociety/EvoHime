package com.evohime.android;

import java.util.HashSet;
import org.junit.Test;
import static org.junit.Assert.*;

public class GithubCiActionsTest {
    @Test public void manualCheckIsOneShotButDoesNotBlockDiagnosis(){
        HashSet<String> receipts=new HashSet<>();
        String key=GithubCiActions.key("chat","Owner/Repo","main","A".repeat(40),"old-turn");
        GithubCiActions actions=new GithubCiActions(key,receipts::contains,receipts::add);
        assertTrue(actions.canCheck());assertTrue(actions.canDiagnose());
        actions.consumeCheck();
        GithubCiActions recreated=new GithubCiActions(key,receipts::contains,receipts::add);
        assertFalse(recreated.canCheck());assertTrue(recreated.canDiagnose());
        recreated.consumeDiagnosis();
        assertFalse(actions.canCheck());assertFalse(actions.canDiagnose());
    }
    @Test public void successfulRepairConsumesOldCardNotNextResponse(){
        HashSet<String> receipts=new HashSet<>();
        String old=GithubCiActions.key("chat","Owner/Repo","main","a".repeat(40),"turn-1");
        String next=GithubCiActions.key("chat","owner/repo","main","a".repeat(40),"turn-2");
        GithubCiActions first=new GithubCiActions(old,receipts::contains,receipts::add);
        first.consumeDiagnosis();
        assertFalse(first.canCheck());assertFalse(first.canDiagnose());
        GithubCiActions second=new GithubCiActions(next,receipts::contains,receipts::add);
        assertTrue(second.canCheck());assertTrue(second.canDiagnose());
        assertNotEquals(old,GithubCiActions.key("other","Owner/Repo","main","a".repeat(40),"turn-1"));
        assertNotEquals(old,GithubCiActions.key("chat","Owner/Repo","other","a".repeat(40),"turn-1"));
        assertEquals(old,GithubCiActions.key("chat","owner/repo","main","A".repeat(40),"turn-1"));
    }
    @Test public void autoPollingDoesNotConsumeManualActionAndRepairConsumesOnlyOnAcceptance()throws Exception{
        java.nio.file.Path source=null;
        for(String root:new String[]{"src/main/java","app/src/main/java","android/app/src/main/java"}){
            java.nio.file.Path candidate=java.nio.file.Paths.get(root,"com/evohime/android/MainActivity.java");
            if(java.nio.file.Files.isRegularFile(candidate)){source=candidate;break;}
        }
        assertNotNull(source);
        String code=new String(java.nio.file.Files.readAllBytes(source),java.nio.charset.StandardCharsets.UTF_8);
        int start=code.indexOf("private void addGithubCi("),end=code.indexOf("private String displayPrompt(",start);
        assertTrue(start>=0&&end>start);
        String block=code.substring(start,end);
        assertTrue(block.contains("inspect(false)"));
        assertTrue(block.contains("if(manual){actions.consumeCheck();"));
        assertTrue(block.contains("ciChecksInFlight.contains(actionKey)"));
        assertTrue(block.contains("GithubAccount.require(MainActivity.this,session)"));
        assertFalse(block.contains("GithubAccount.require(this,session)"));
        assertTrue(block.contains("if(submitChat(repairPrompt,false,repairPrompt)){"));
        assertTrue(block.contains("actions.consumeDiagnosis();check.setVisibility(View.GONE);diagnose.setVisibility(View.GONE);"));
        assertFalse(block.contains("check.performClick()"));
    }
}
