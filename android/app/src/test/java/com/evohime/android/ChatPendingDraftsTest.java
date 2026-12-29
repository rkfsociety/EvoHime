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
    @Test public void visibleQueueActionsPersistBeforeChangingLiveOrder()throws Exception{
        Store store=new Store();ChatPendingDrafts drafts=new ChatPendingDrafts(store);
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"model","active",ChatEffort.AUTO);
        ChatSendQueue.Item b=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"model","edit",ChatEffort.AUTO);
        ChatSendQueue.Item c=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"model","cancel",ChatEffort.AUTO);
        ChatSendQueue.Item d=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"model","keep",ChatEffort.AUTO);
        for(ChatSendQueue.Item item:List.of(a,b,c,d)){assertTrue(drafts.enqueue("chat",item.turnId,item.prompt));assertTrue(q.offer(item));}
        assertSame(a,q.begin());assertTrue(drafts.remove("chat",a.turnId));
        assertFalse(q.editWaiting(a,drafts));assertFalse(q.discardWaiting(a,drafts));
        store.drafts.put("chat","existing");assertFalse(q.editWaiting(b,drafts));assertEquals(4,q.size());
        assertEquals("existing",store.draft("chat"));store.drafts.remove("chat");
        store.fail=true;assertFalse(q.editWaiting(b,drafts));assertFalse(q.discardWaiting(c,drafts));assertEquals(4,q.size());store.fail=false;
        assertTrue(q.editWaiting(b,drafts));assertEquals("edit",store.draft("chat"));
        assertTrue(q.discardWaiting(c,drafts));assertEquals(1,q.waitingCount());assertEquals(List.of(d.turnId),drafts.ids("chat"));
        assertEquals("edit",store.draft("chat"));
        q.complete(a);assertSame(d,q.begin());assertFalse(q.discardWaiting(d,drafts));q.complete(d);assertTrue(q.isEmpty());
    }
    @Test public void recoveredPendingEntriesBlockOnlyKnownProviderOrFailClosedForLegacy()throws Exception{
        Store store=new Store();ChatPendingDrafts drafts=new ChatPendingDrafts(store);
        assertTrue(drafts.enqueue("chat","new","text","","","","routmy"));
        assertTrue(drafts.enqueue("chat","legacy","old"));
        List<ChatPendingDrafts.Entry> recovered=drafts.reconcile("chat",Set.of());
        assertTrue(recovered.get(0).blocksProvider(RouterProvider.ROUTMY));
        assertFalse(recovered.get(0).blocksProvider(RouterProvider.DEEPSEEK));
        for(RouterProvider route:RouterProvider.values())assertTrue(recovered.get(1).blocksProvider(route));
        assertFalse(drafts.enqueue("chat","invalid","text","","","","unknown"));
        assertTrue(drafts.remove("chat","legacy"));
        assertEquals("routmy",drafts.reconcile("chat",Set.of()).get(0).provider);
    }
    @Test public void failedPersistenceDoesNotClearDraftAndCapacityIsBounded()throws Exception{
        Store store=new Store();ChatPendingDrafts queue=new ChatPendingDrafts(store);
        store.drafts.put("chat","typed");store.fail=true;
        assertFalse(queue.enqueue("chat","one","typed"));assertEquals("typed",store.draft("chat"));
        store.fail=false;
        for(int i=0;i<ChatPendingDrafts.LIMIT;i++)assertTrue(queue.enqueue("chat","id"+i,"text"+i));
        assertFalse(queue.enqueue("chat","overflow","text"));assertEquals(ChatPendingDrafts.LIMIT,queue.ids("chat").size());
    }
    @Test public void imagePendingRecoveryPreservesExactBindingAndCannotBecomeText()throws Exception{
        Store store=new Store();ChatPendingDrafts queue=new ChatPendingDrafts(store);
        String digest="a".repeat(64);
        ChatSendQueue.Item item=ChatSendQueue.Item.image("chat",RouterProvider.LITEROUTER,"vision","describe",ChatEffort.AUTO,digest);
        assertEquals(digest,item.imageDigest);assertFalse(item.useTools);assertFalse(item.useMemory);assertFalse(item.useNetwork);
        assertTrue(queue.enqueue("chat",item.turnId,item.prompt,digest,item.provider.id,item.model));
        assertFalse(queue.enqueue("chat","bad","text","broken",item.provider.id,item.model));
        assertFalse(queue.enqueue("chat","bad2","text",digest,"",item.model));
        ChatPendingDrafts reopened=new ChatPendingDrafts(store);
        ChatPendingDrafts.Entry entry=reopened.reconcile("chat",Set.of()).get(0);
        assertEquals(digest,entry.imageDigest);assertEquals(item.provider.id,entry.imageProvider);assertEquals(item.model,entry.imageModel);
        assertFalse(reopened.moveToDraft("chat",item.turnId));assertEquals("",store.draft("chat"));
        ChatSendQueue.Item restored=ChatSendQueue.Item.restoredImage("chat",entry.turn,item.provider,item.model,entry.prompt,item.effort,entry.imageDigest);
        assertEquals(item.turnId,restored.turnId);assertEquals(digest,restored.imageDigest);assertEquals(item.effort,restored.effort);assertEquals(0,restored.accessGrant);
        assertTrue(reopened.reconcile("chat",Set.of(item.turnId)).isEmpty());
    }
    @Test public void imageByteReaderRejectsOversizeRatherThanTruncating()throws Exception{
        byte[] source={1,2,3,4};
        assertArrayEquals(source,ChatImageDrafts.readBounded(new java.io.ByteArrayInputStream(source),4));
        try{ChatImageDrafts.readBounded(new java.io.ByteArrayInputStream(source),3);fail("size limit ignored");}
        catch(java.io.IOException expected){}
        assertEquals("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",ChatImageDrafts.sha256(new byte[0]));
    }
    @Test public void cancellingPausedQueueKeepsSeparateUnacceptedDraftsAfterReopen()throws Exception{
        Store store=new Store();ChatPendingDrafts pending=new ChatPendingDrafts(store);
        ChatSendQueue queue=new ChatSendQueue();
        ChatSendQueue.Item accepted=ChatSendQueue.Item.retryAccepted("chat","accepted",RouterProvider.LITEROUTER,
                "model","saved",ChatEffort.AUTO,false,false,false,"","","",0);
        ChatSendQueue.Item b=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"model","second",ChatEffort.AUTO);
        ChatSendQueue.Item c=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"model","third",ChatEffort.AUTO);
        assertTrue(queue.offer(accepted));assertTrue(pending.enqueue("chat",b.turnId,b.prompt));assertTrue(queue.offer(b));
        assertTrue(pending.enqueue("chat",c.turnId,c.prompt));assertTrue(queue.offer(c));
        assertSame(accepted,queue.begin());queue.fail(accepted);
        store.drafts.put("chat","new draft");
        List<ChatSendQueue.Item> cancelled=queue.clearPaused();
        assertEquals(List.of(accepted,b,c),cancelled);assertTrue(cancelled.get(0).persisted);
        ChatPendingDrafts reopened=new ChatPendingDrafts(store);
        List<ChatPendingDrafts.Entry> remaining=reopened.reconcile("chat",Set.of(accepted.turnId));
        assertEquals(List.of(b.turnId,c.turnId),reopened.ids("chat"));
        assertEquals("second",remaining.get(0).prompt);assertEquals("third",remaining.get(1).prompt);
        assertEquals("new draft",store.draft("chat"));
        assertTrue(queue.isEmpty());assertFalse(queue.isPaused());
    }
}
