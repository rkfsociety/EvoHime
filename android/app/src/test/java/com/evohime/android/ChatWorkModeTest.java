package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ChatWorkModeTest {
    @Test public void defaultsToGreenAndNoAutomaticPublication(){
        ChatWorkMode.Session s=new ChatWorkMode.Session();
        assertEquals(ChatWorkMode.ASK,s.current());assertEquals(0,s.grant());
        assertFalse(s.allowsAutomaticPublish(0,"owner/repo","main","owner/repo","main"));
    }
    @Test public void fullModeOnlyAuthorizesTheBoundTarget(){
        ChatWorkMode.Session s=new ChatWorkMode.Session();s.select(ChatWorkMode.FULL);
        long g=s.grant();assertTrue(g>0);
        assertTrue(s.allowsAutomaticPublish(g,"owner/repo","main","Owner/Repo","main"));
        assertFalse(s.allowsAutomaticPublish(g,"owner/repo","main","owner/other","main"));
        assertFalse(s.allowsAutomaticPublish(g,"owner/repo","main","owner/repo","dev"));
        assertFalse(s.allowsAutomaticPublish(g,"","","owner/repo","main"));
        assertFalse(s.allowsAutomaticPublish(g,"owner/repo","","owner/repo","main"));
        assertFalse(s.allowsAutomaticPublish(0,"owner/repo","main","owner/repo","main"));
    }
    @Test public void switchingBackOrLeavingRevokesOldQueuedGrants(){
        ChatWorkMode.Session s=new ChatWorkMode.Session();s.select(ChatWorkMode.FULL);long old=s.grant();
        s.select(ChatWorkMode.ASK);assertEquals(0,s.grant());
        s.select(ChatWorkMode.FULL);long next=s.grant();assertNotEquals(old,next);
        assertFalse(s.allowsAutomaticPublish(old,"owner/repo","main","owner/repo","main"));
        assertTrue(s.allowsAutomaticPublish(next,"owner/repo","main","owner/repo","main"));
        s.reset();assertFalse(s.allowsAutomaticPublish(next,"owner/repo","main","owner/repo","main"));
    }
    @Test public void persistedModeRequiresExactScopeAndDoesNotReviveOldGrant(){
        String scope=ChatWorkMode.scope("chat-a","project",1,"Owner/Repo","main","session",true);
        String other=ChatWorkMode.scope("chat-b","project",1,"owner/repo","main","session",true);
        String newAccount=ChatWorkMode.scope("chat-a","project",1,"owner/repo","main","new-session",true);
        String newBranch=ChatWorkMode.scope("chat-a","project",1,"owner/repo","dev","session",true);
        ChatWorkMode.Session s=new ChatWorkMode.Session();
        s.restore(scope,scope);long grant=s.grant();assertTrue(grant>0);
        s.restore(scope,scope);assertEquals(grant,s.grant());
        s.restore(other,scope);assertEquals(ChatWorkMode.ASK,s.current());
        s.restore(scope,scope);assertNotEquals(grant,s.grant());
        assertFalse(s.allowsAutomaticPublish(grant,"owner/repo","main","owner/repo","main"));
        s.restore(newAccount,scope);assertEquals(ChatWorkMode.ASK,s.current());
        s.restore(newBranch,scope);assertEquals(ChatWorkMode.ASK,s.current());
        ChatWorkMode.Session reopened=new ChatWorkMode.Session();
        reopened.restore(scope,scope);assertEquals(ChatWorkMode.FULL,reopened.current());
        reopened.restore(scope,"");assertEquals(ChatWorkMode.ASK,reopened.current());
    }
}
