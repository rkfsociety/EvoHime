package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ChatDispatchSlotsTest {
    private ChatSendQueue.Item item(String id,String prompt,RouterProvider provider){
        return new ChatSendQueue.Item(id,provider,"model-"+id,prompt,ChatEffort.AUTO);
    }

    @Test public void threeChatsStartConcurrentlyAndFourthWaitsInOrder(){
        ChatDispatchSlots slots=new ChatDispatchSlots();
        slots.request("a");slots.request("a");slots.request("b");slots.request("c");slots.request("d");
        assertEquals("a",slots.beginNext());assertEquals("b",slots.beginNext());assertEquals("c",slots.beginNext());
        assertNull(slots.beginNext());assertEquals(3,slots.count());
        assertTrue(slots.running("a"));assertTrue(slots.running("b"));assertFalse(slots.running("d"));
        slots.complete("a");slots.request("a");
        assertEquals("d",slots.beginNext());assertNull(slots.beginNext());
        slots.complete("c");assertEquals("a",slots.beginNext());
        assertTrue(slots.running("b"));assertTrue(slots.running("d"));assertEquals(3,slots.count());
        slots.complete("a");slots.complete("b");slots.complete("d");assertEquals(0,slots.count());
    }

    @Test public void independentlyPausedFifoDoesNotBlockAnotherChat(){
        ChatDispatchSlots slots=new ChatDispatchSlots();
        ChatSendQueue first=new ChatSendQueue(),second=new ChatSendQueue();
        ChatSendQueue.Item a1=item("a","first",RouterProvider.LITEROUTER),a2=item("a","second",RouterProvider.LITEROUTER);
        ChatSendQueue.Item b1=item("b","other",RouterProvider.DEEPSEEK);
        assertTrue(first.offer(a1));assertTrue(first.offer(a2));assertTrue(second.offer(b1));
        slots.request("a");slots.request("b");assertEquals("a",slots.beginNext());assertEquals("b",slots.beginNext());
        assertSame(a1,first.begin());assertSame(b1,second.begin());
        assertFalse(first.canBegin());assertFalse(second.canBegin());
        first.fail(a1);slots.complete("a");
        assertTrue(first.isPaused());assertFalse(first.canBegin());
        assertTrue(slots.running("b"));assertTrue(second.containsProvider(RouterProvider.DEEPSEEK));
        assertFalse(second.containsProvider(RouterProvider.LITEROUTER));
        second.complete(b1);slots.complete("b");assertTrue(second.isEmpty());
        first.resume();assertTrue(first.canBegin());slots.request("a");assertEquals("a",slots.beginNext());
        assertSame(a1,first.begin());first.complete(a1);slots.complete("a");
        slots.request("a");assertEquals("a",slots.beginNext());assertSame(a2,first.begin());
        first.complete(a2);slots.complete("a");assertTrue(first.isEmpty());
    }

    @Test public void waitingCancellationDoesNotReleaseRunningSlot(){
        ChatDispatchSlots slots=new ChatDispatchSlots();
        slots.request("a");slots.request("b");assertEquals("a",slots.beginNext());
        slots.request("a");slots.cancelWaiting("a");slots.cancelWaiting("b");
        assertTrue(slots.running("a"));assertNull(slots.beginNext());
        slots.complete("a");assertEquals(0,slots.count());
    }

    @Test public void separateWorkModesDoNotRevokeOrGrantEachOther(){
        ChatWorkMode.Session first=new ChatWorkMode.Session(),second=new ChatWorkMode.Session();
        first.restore("a","a");second.restore("b","");
        long grant=first.grant();assertTrue(grant>0);
        assertFalse(second.allowsAutomaticPublish(grant,"owner/repo","main","owner/repo","main"));
        assertTrue(first.allowsAutomaticPublish(grant,"owner/repo","main","owner/repo","main"));
        second.restore("b","b");long secondGrant=second.grant();
        first.reset();assertFalse(first.allowsAutomaticPublish(grant,"owner/repo","main","owner/repo","main"));
        assertTrue(second.allowsAutomaticPublish(secondGrant,"owner/repo","main","owner/repo","main"));
    }
}
