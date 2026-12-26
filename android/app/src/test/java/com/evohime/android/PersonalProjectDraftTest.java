package com.evohime.android;

import org.junit.Test;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import static org.junit.Assert.*;

public class PersonalProjectDraftTest {
    @Test public void visibleTextIsBoundedWithoutSilentTruncation(){
        assertEquals("Изучи проект",PersonalProjectDraft.objective("  Изучи\n проект  "));
        assertEquals("",PersonalProjectDraft.objective(" \t\n"));
        String exact="а".repeat(256);
        assertEquals(512,exact.getBytes(StandardCharsets.UTF_8).length);
        assertEquals(exact,PersonalProjectDraft.objective(exact));
        assertEquals("",PersonalProjectDraft.objective(exact+"а"));
    }
    @Test public void projectIdentityMustStillMatchTheUsersSelection(){
        ChatCatalog.Item selected=new ChatCatalog.Item("p","Project","",false,"owner/repo","main",42);
        assertTrue(PersonalProjectDraft.sameTarget(selected,new ChatCatalog.Item("p","Project","",false,"owner/repo","main",42)));
        assertFalse(PersonalProjectDraft.sameTarget(selected,new ChatCatalog.Item("p","Project","",false,"owner/repo","dev",42)));
        assertFalse(PersonalProjectDraft.sameTarget(selected,new ChatCatalog.Item("p","Project","",false,"owner/repo","main",43)));
        assertFalse(PersonalProjectDraft.sameTarget(selected,new ChatCatalog.Item("other","Project","",false,"owner/repo","main",42)));
        assertFalse(PersonalProjectDraft.sameTarget(selected,null));
    }
    @Test public void confirmationOnlyOpensAnExistingDraftWorkflow()throws Exception{
        Path source=null;
        for(String root:new String[]{"src/main","app/src/main","android/app/src/main"}){
            Path p=Paths.get(root,"java","com","evohime","android","MainActivity.java");
            if(Files.isRegularFile(p)){source=p;break;}
        }
        assertNotNull(source);
        String code=new String(Files.readAllBytes(source),StandardCharsets.UTF_8);
        int start=code.indexOf("private void showPersonalProjectDraft("),end=code.indexOf("private boolean isCurrentMessage(",start);
        assertTrue(start>=0&&end>start);
        String flow=code.substring(start,end);
        assertTrue(flow.contains("PersonalProjectDraft.sameTarget("));
        assertTrue(flow.contains("catalog.addChat(chosen.id)"));
        assertTrue(flow.contains("chatDrafts.put(child,goal)"));
        assertFalse(flow.contains("submitChat("));
        assertFalse(flow.contains("startNextMessage("));
        assertFalse(flow.contains(".sendQueue"));
        assertFalse(flow.contains("setChatAccess("));
    }
}
