package com.evohime.android;

import org.junit.Test;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Set;
import static org.junit.Assert.*;

public class ChatPendingDraftsTest {
    private static final class Store implements ChatPendingDrafts.Store {
        final HashMap<String,List<ChatPendingDrafts.Entry>> pending=new HashMap<>();
        final HashMap<String,String> drafts=new HashMap<>();
        boolean fail;
        public List<ChatPendingDrafts.Entry> read(String chat){return new ArrayList<>(pending.getOrDefault(chat,new ArrayList<>()));}
        public String draft(String chat){return drafts.getOrDefault(chat,"");}
        public boolean write(String chat,List<ChatPendingDrafts.Entry> entries,String draft){
            if(fail)return false;
            pending.put(chat,new ArrayList<>(entries));
            if(draft!=null)drafts.put(chat,draft);
            return true;
        }
    }
    @Test public void crashRecoveryKeepsOnlyUnacceptedTurnsInOriginalOrder()throws Exception{
        Store store=new Store();
        ChatPendingDrafts queue=new ChatPendingDrafts(store);
        assertTrue(queue.enqueue("chat","one","accepted"));
        assertTrue(queue.enqueue("chat","two","second"));
        assertTrue(queue.enqueue("chat","three","third"));
        assertTrue(queue.enqueue("other","one","unrelated"));
        ChatPendingDrafts reopened=new ChatPendingDrafts(store);
        List<ChatPendingDrafts.Entry> drafts=reopened.reconcile("chat",Set.of("one"));
        assertEquals(2,drafts.size());
        assertEquals("second",drafts.get(0).prompt);assertEquals("third",drafts.get(1).prompt);
        assertEquals(List.of("one"),reopened.ids("other"));
        assertTrue(reopened.moveToDraft("chat","two"));
        assertEquals("second",store.draft("chat"));assertEquals(List.of("three"),reopened.ids("chat"));
        assertFalse(reopened.moveToDraft("chat","three"));
        assertTrue(reopened.remove("chat","three"));assertTrue(reopened.ids("chat").isEmpty());
    }
    @Test public void recoveredDraftCanBeMovedWhileLiveTurnRuns()throws Exception{
        Store store=new Store();ChatPendingDrafts drafts=new ChatPendingDrafts(store);
        assertTrue(drafts.enqueue("chat","old","recovered"));
        assertTrue(drafts.enqueue("chat","other-old","discard"));
        ChatSendQueue live=new ChatSendQueue();
        ChatSendQueue.Item active=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"model","active",ChatEffort.AUTO);
        assertTrue(live.offer(active));assertSame(active,live.begin());
        assertTrue(drafts.enqueue("chat",active.turnId,active.prompt));
        assertTrue(drafts.moveToDraft("chat","old"));
        assertTrue(drafts.remove("chat","other-old"));
        assertEquals("recovered",store.draft("chat"));
        assertEquals(List.of(active.turnId),drafts.ids("chat"));
        assertEquals(1,live.size());assertNull(live.begin());live.complete(active);
        assertTrue(live.isEmpty());
    }
    @Test public void failedPersistenceDoesNotClearDraftAndCapacityIsBounded()throws Exception{
        Store store=new Store();ChatPendingDrafts queue=new ChatPendingDrafts(store);
        store.drafts.put("chat","typed");store.fail=true;
        assertFalse(queue.enqueue("chat","one","typed"));assertEquals("typed",store.draft("chat"));
        store.fail=false;
        for(int i=0;i<ChatPendingDrafts.LIMIT;i++)assertTrue(queue.enqueue("chat","id"+i,"text"+i));
        assertFalse(queue.enqueue("chat","overflow","text"));assertEquals(ChatPendingDrafts.LIMIT,queue.ids("chat").size());
    }
}
