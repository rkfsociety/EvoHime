package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ChatSendQueueTest {
    @Test public void stopOnlyForActiveChatWithEmptyComposer(){
        ChatSendQueue.Item active=item("chat","work");
        assertTrue(ChatSendQueue.showStop(active,"chat",""));
        assertTrue(ChatSendQueue.showStop(active,"chat","  "));
        assertFalse(ChatSendQueue.showStop(active,"chat","next"));
        assertFalse(ChatSendQueue.showStop(active,"other",""));
        assertFalse(ChatSendQueue.showStop(null,"chat",""));
    }
    private ChatSendQueue.Item item(String chat,String text){return new ChatSendQueue.Item(chat,RouterProvider.LITEROUTER,"model",text,ChatEffort.AUTO);}
    @Test public void recoveryUsesOriginalTurnWithoutAutomaticGrant(){
        ChatSendQueue.Item a=ChatSendQueue.Item.recovery("chat","turn","session","owner/repo","main",42);
        assertEquals("turn",a.turnId);assertEquals("chat",a.chatId);
        assertEquals("owner/repo",a.githubRepository);assertEquals("main",a.githubBranch);
        assertEquals(42L,a.githubAccountId);assertEquals(0L,a.accessGrant);
        ChatWorkMode.Session mode=new ChatWorkMode.Session();mode.select(ChatWorkMode.FULL);
        assertFalse(mode.allowsAutomaticPublish(a.accessGrant,a.githubRepository,a.githubBranch,a.githubRepository,a.githubBranch));
    }
    @Test public void acceptedRetryPreservesPromptAndDoesNotGrantAutomaticPublish(){
        ChatSendQueue.Item item=ChatSendQueue.Item.retryAccepted("chat","turn",RouterProvider.UNOROUTER,"model","prompt",ChatEffort.HIGH,true,true,false,"session","owner/repo","main",42);
        assertEquals("turn",item.turnId);assertEquals("prompt",item.prompt);
        assertTrue(item.persisted);assertEquals(0L,item.accessGrant);
        assertEquals(RouterProvider.UNOROUTER,item.provider);assertTrue(item.useTools);
        assertEquals("draft",ChatSendQueue.recoverUnstored(java.util.Collections.singletonList(item),"draft"));
    }
    @Test public void rejectsDuplicateTurnIdentityEvenWhileRunningOrPaused(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=item("chat","first");
        ChatSendQueue.Item duplicate=ChatSendQueue.Item.restoredPending("chat",a.turnId,RouterProvider.LITEROUTER,"model","first",ChatEffort.AUTO,false,false,false,"","","",0);
        assertTrue(q.offer(a));assertFalse(q.offer(a));assertFalse(q.offer(duplicate));
        assertSame(a,q.begin());assertFalse(q.offer(duplicate));
        q.fail(a);assertFalse(q.offer(duplicate));assertEquals(1,q.size());
        q.resume();assertSame(a,q.begin());q.complete(a);assertTrue(q.isEmpty());
    }
    @Test public void protectsOnlyTheQueuedConversationIncludingPausedTurns(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=item("chat","first"),b=item("chat","second");
        assertFalse(q.containsChat("chat"));assertTrue(q.offer(a));assertTrue(q.offer(b));
        assertTrue(q.containsChat("chat"));assertFalse(q.containsChat("other"));
        assertSame(a,q.begin());assertTrue(q.containsChat("chat"));
        q.fail(a);assertTrue(q.containsChat("chat"));
        q.resume();assertSame(a,q.begin());q.complete(a);assertTrue(q.containsChat("chat"));
        assertSame(b,q.begin());q.complete(b);assertFalse(q.containsChat("chat"));
    }
    @Test public void catalogManagementIsIndependentOfAnotherRunningChat(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item active=item("active","work"),review=item("review","publish");
        assertTrue(q.offer(active));assertSame(active,q.begin());
        assertTrue(q.canManageChat("idle","active",true,false,false,active,review));
        assertFalse(q.canManageChat("active","active",true,false,false,active,review));
        assertFalse(q.canManageChat("review","active",true,false,false,active,review));
        assertFalse(q.canManageChat("idle","active",true,true,false,active,review));
        assertFalse(q.canManageChat("voice","active",true,false,true,active,review));
        q.fail(active);
        assertFalse(q.canManageChat("active","active",false,false,false,null,null));
        assertTrue(q.canManageChat("idle","active",true,false,false,null,null));
        q.clearPaused();
        assertTrue(q.canManageChat("active","active",false,false,false,null,null));
    }
    @Test public void acceptsDuringActiveTurnAndPreservesOrder(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=item("chat","first"),b=item("chat","second");
        assertTrue(q.offer(a));assertSame(a,q.begin());assertTrue(q.offer(b));
        assertNull(q.begin());q.complete(a);assertSame(b,q.begin());q.complete(b);assertTrue(q.isEmpty());
    }
    @Test public void cancelWaitingNeverCancelsRunningOrAcceptedTurn(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=item("chat","first"),b=item("chat","second"),c=item("chat","third");
        q.offer(a);q.begin();q.offer(b);q.offer(c);
        assertEquals(2,q.waitingCount());assertFalse(q.cancelWaiting(a));
        assertTrue(q.cancelWaiting(b));assertFalse(q.cancelWaiting(b));
        q.complete(a);assertSame(c,q.begin());q.fail(c);
        assertFalse(q.cancelWaiting(c));
        q.clearPaused();assertTrue(q.isEmpty());
        ChatSendQueue.Item accepted=item("chat","accepted");accepted.persisted=true;
        q.offer(accepted);assertFalse(q.cancelWaiting(accepted));
        ChatSendQueue.Item continuation=item("chat","/continue");q.offer(continuation);assertFalse(q.cancelWaiting(continuation));
    }
    @Test public void eachQueuedMessageKeepsItsOwnRouteAndEffort(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item first=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"first-model","first",ChatEffort.HIGH);
        ChatSendQueue.Item next=new ChatSendQueue.Item("chat",RouterProvider.UNOROUTER,"next-model","next",ChatEffort.OFF);
        assertTrue(q.offer(first));assertSame(first,q.begin());assertTrue(q.offer(next));
        q.fail(first);q.resume();assertSame(first,q.begin());assertEquals(ChatEffort.HIGH,first.effort);
        q.complete(first);assertSame(next,q.begin());assertEquals(ChatEffort.OFF,next.effort);
        assertEquals(RouterProvider.UNOROUTER,next.provider);assertEquals("next-model",next.model);
    }
    @Test public void recoveredBatchPreservesIdsOrderAndDoesNotGrantPublication(){
        ChatSendQueue q=new ChatSendQueue();ChatSendQueue.Item a=item("chat","first");
        ChatSendQueue.Item b=ChatSendQueue.Item.restoredPending("chat","old-b",RouterProvider.LITEROUTER,"model","second",ChatEffort.AUTO,false,true,false,"session","owner/repo","main",42);
        ChatSendQueue.Item c=ChatSendQueue.Item.restoredPending("chat","old-c",RouterProvider.LITEROUTER,"model","third",ChatEffort.AUTO,false,true,false,"session","owner/repo","main",42);
        assertTrue(q.offer(a));assertSame(a,q.begin());
        assertFalse(q.offerRecovered(java.util.List.of(b,b)));assertEquals(1,q.size());
        assertTrue(q.offerRecovered(java.util.List.of(b,c)));assertFalse(q.offerRecovered(java.util.List.of(b)));
        assertEquals(0L,b.accessGrant);assertFalse(b.persisted);assertEquals("old-b",b.turnId);
        q.fail(a);assertTrue(q.isPaused());assertNull(q.begin());q.resume();assertSame(a,q.begin());
        q.complete(a);assertSame(b,q.begin());q.complete(b);assertSame(c,q.begin());q.complete(c);assertTrue(q.isEmpty());
    }
    @Test public void restoredBatchRejectsDifferentChatAndCapacityAtomically(){
        ChatSendQueue q=new ChatSendQueue();q.offer(item("chat","first"));
        assertFalse(q.offerRecovered(java.util.List.of(item("chat","second"),item("other","third"))));assertEquals(1,q.size());
        for(int i=1;i<ChatSendQueue.LIMIT;i++)q.offer(item("chat","more"));
        assertFalse(q.offerRecovered(java.util.List.of(item("chat","overflow"))));assertEquals(ChatSendQueue.LIMIT,q.size());
    }
    @Test public void failurePausesHeadAndRetryKeepsIdentity(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=item("chat","first"),b=item("chat","next");
        q.offer(a);q.begin();q.fail(a);q.offer(b);
        assertTrue(q.isPaused());assertNull(q.begin());assertEquals(2,q.size());
        q.resume();assertSame(a,q.begin());q.complete(a);assertSame(b,q.begin());
    }
    @Test public void cancellingKeepsAcceptedMessagesAndRecoversUnstoredDraft(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=item("chat","accepted"),b=item("chat","not sent"),c=item("chat","also waiting");
        q.offer(a);q.offer(b);q.offer(c);q.begin();a.persisted=true;q.fail(a);
        java.util.List<ChatSendQueue.Item> cancelled=q.clearPaused();
        assertEquals(3,cancelled.size());assertTrue(q.isEmpty());
        assertEquals("not sent\n\nalso waiting\n\nnew draft",ChatSendQueue.recoverUnstored(cancelled,"new draft"));
    }
    @Test public void cancellationBeforeAcceptanceRestoresTheFailedPrompt(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=item("chat","failed before save");
        q.offer(a);q.fail(q.begin());
        assertEquals("failed before save",ChatSendQueue.recoverUnstored(q.clearPaused(),""));
    }
    @Test public void boundedAndCannotMixChats(){
        ChatSendQueue q=new ChatSendQueue();
        q.offer(item("a","first"));assertFalse(q.offer(item("b","other")));
        for(int i=1;i<ChatSendQueue.LIMIT;i++)assertTrue(q.offer(item("a","next")));
        assertTrue(q.isFull());assertFalse(q.offer(item("a","overflow")));
        q.fail(q.begin());q.clearPaused();assertTrue(q.isEmpty());assertFalse(q.isPaused());
    }
    @Test public void memoryConsentIsCapturedPerQueuedMessage(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"model","a",ChatEffort.AUTO,true);
        ChatSendQueue.Item b=item("chat","b");
        assertTrue(q.offer(a));assertTrue(q.offer(b));
        assertTrue(q.begin().useMemory);q.complete(a);assertFalse(q.begin().useMemory);
    }
    @Test public void toolsConsentIsCapturedPerQueuedMessage(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"model","a",ChatEffort.AUTO,false,true);
        assertTrue(q.offer(a));assertTrue(q.offer(item("chat","b")));
        assertTrue(q.begin().useTools);q.complete(a);assertFalse(q.begin().useTools);
    }
    @Test public void networkConsentIsIndependentAndCapturedPerTurn(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"model","a",ChatEffort.AUTO,false,false,true);
        assertTrue(q.offer(a));assertTrue(q.offer(item("chat","b")));
        assertTrue(q.begin().useNetwork);assertFalse(a.useTools);q.complete(a);assertFalse(q.begin().useNetwork);
    }
    @Test public void accessGrantIsFrozenAndLegacyItemsRequireConfirmation(){
        ChatSendQueue q=new ChatSendQueue();ChatWorkMode.Session mode=new ChatWorkMode.Session();
        mode.select(ChatWorkMode.FULL);
        ChatSendQueue.Item a=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"model","a",ChatEffort.AUTO,false,false,false,"session","owner/repo","main",1,mode.grant());
        assertTrue(q.offer(a));assertTrue(q.offer(item("chat","b")));
        long grant=q.begin().accessGrant;assertTrue(grant>0);
        mode.select(ChatWorkMode.ASK);q.fail(a);q.resume();assertEquals(grant,q.begin().accessGrant);
        assertFalse(mode.allowsAutomaticPublish(grant,"owner/repo","main","owner/repo","main"));
        q.complete(a);assertEquals(0,q.begin().accessGrant);
    }
    @Test public void githubScopeIsFrozenPerTurn(){
        ChatSendQueue q=new ChatSendQueue();
        ChatSendQueue.Item a=new ChatSendQueue.Item("chat",RouterProvider.LITEROUTER,"model","a",ChatEffort.AUTO,false,false,false,"session-a");
        assertTrue(q.offer(a));assertTrue(q.offer(item("chat","b")));
        assertEquals("session-a",q.begin().githubSession);q.complete(a);assertEquals("",q.begin().githubSession);
    }
}
