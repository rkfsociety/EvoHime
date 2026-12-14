package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ChatSendQueueTest {
    private ChatSendQueue.Item item(String chat,String text){return new ChatSendQueue.Item(chat,RouterProvider.LITEROUTER,"model",text);}
    @Test public void acceptsDuringActiveTurnAndPreservesOrder(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=item("chat","first"),b=item("chat","second");
        assertTrue(q.offer(a));assertSame(a,q.begin());assertTrue(q.offer(b));
        assertNull(q.begin());q.complete(a);assertSame(b,q.begin());q.complete(b);assertTrue(q.isEmpty());
    }
    @Test public void failurePausesHeadAndRetryKeepsIdentity(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=item("chat","first"),b=item("chat","next");
        q.offer(a);q.begin();q.fail(a);q.offer(b);
        assertTrue(q.isPaused());assertNull(q.begin());assertEquals(2,q.size());
        q.resume();assertSame(a,q.begin());q.complete(a);assertSame(b,q.begin());
    }
    @Test public void boundedAndCannotMixChats(){
        ChatSendQueue q=new ChatSendQueue();
        q.offer(item("a","first"));assertFalse(q.offer(item("b","other")));
        for(int i=1;i<ChatSendQueue.LIMIT;i++)assertTrue(q.offer(item("a","next")));
        assertTrue(q.isFull());assertFalse(q.offer(item("a","overflow")));
        q.fail(q.begin());q.clearPaused();assertTrue(q.isEmpty());assertFalse(q.isPaused());
    }
}
