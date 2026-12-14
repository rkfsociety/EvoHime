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
    @Test public void newInstanceRestoresSharedStoreAndClearsSentDraft(){
        java.util.HashMap<String,String> store=new java.util.HashMap<>();
        ChatDrafts first=new ChatDrafts(id->store.getOrDefault(id,""),(id,value)->{
            if(value.isEmpty())store.remove(id);else store.put(id,value);
        });
        first.put("one","неотправленный текст");
        first.put("two","другой чат");
        ChatDrafts restored=new ChatDrafts(id->store.getOrDefault(id,""),(id,value)->{
            if(value.isEmpty())store.remove(id);else store.put(id,value);
        });
        assertEquals("неотправленный текст",restored.get("one"));
        org.junit.Assert.assertTrue(restored.hasDraft("one"));
        org.junit.Assert.assertFalse(restored.hasDraft("missing"));
        restored.put("one","");
        assertEquals("",first.get("one"));
        org.junit.Assert.assertFalse(first.hasDraft("one"));
        assertEquals("другой чат",first.get("two"));
        org.junit.Assert.assertFalse(store.containsKey("one"));
    }
    @Test public void missingConversationAndUnchangedTextDoNotWrite(){
        ChatDrafts drafts=new ChatDrafts(id->"same",(id,value)->{
            org.junit.Assert.fail("Unexpected write");
        });
        drafts.put("","ignored");
        drafts.put("one","same");
        assertEquals("",drafts.get(""));
    }
}
