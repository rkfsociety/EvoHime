package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.assertEquals;

public class ChatDraftsTest {
    @Test public void draftsAreIsolatedByConversationId(){
        ChatDrafts drafts=new ChatDrafts();
        drafts.put("first","first draft");
        drafts.put("second","second draft");
        assertEquals("first draft",drafts.get("first"));
        assertEquals("second draft",drafts.get("second"));
        assertEquals("",drafts.get("new"));
    }
    @Test public void clearingDraftDoesNotClearOtherConversations(){
        ChatDrafts drafts=new ChatDrafts();
        drafts.put("first","sent");
        drafts.put("second","unsent");
        drafts.put("first","");
        assertEquals("",drafts.get("first"));
        assertEquals("unsent",drafts.get("second"));
    }
}
