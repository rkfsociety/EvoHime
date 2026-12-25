package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class EvaTaskNoticeTest {
    @Test public void noticesAreScopedToTurnAndChat(){
        assertNotEquals(EvaTaskNotice.tag("a","1"),EvaTaskNotice.tag("a","2"));
        assertNotEquals(EvaTaskNotice.tag("a","1"),EvaTaskNotice.tag("b","1"));
    }
    @Test public void newerNoticeCanReplaceOnlyTheSameChat(){
        assertTrue(EvaTaskNotice.belongsToChat(EvaTaskNotice.tag("a","old"),"a"));
        assertFalse(EvaTaskNotice.belongsToChat(EvaTaskNotice.tag("ab","old"),"a"));
        assertFalse(EvaTaskNotice.belongsToChat(null,"a"));
        assertFalse(EvaTaskNotice.belongsToChat("other","a"));
        assertFalse(EvaTaskNotice.belongsToChat("eva::old",""));
    }
    @Test public void soundIsOptInAndCannotBypassTheBlockedQuietChannel(){
        assertEquals("eva_task_results",EvaTaskNotice.channelFor(false,false));
        assertEquals("eva_task_results_sound_v1",EvaTaskNotice.channelFor(true,false));
        assertNull(EvaTaskNotice.channelFor(false,true));
        assertNull(EvaTaskNotice.channelFor(true,true));
    }
    @Test public void answersAndApprovalAreNotClaimedAsPublished(){
        assertEquals("Ева ответила",EvaTaskNotice.Kind.REPLY.title);
        assertEquals("Еве нужно ваше решение",EvaTaskNotice.Kind.REVIEW.title);
        assertNotEquals(EvaTaskNotice.Kind.PUBLISHED.title,EvaTaskNotice.Kind.REPLY.title);
        assertEquals("Eva replied",EvaTaskNotice.Kind.REPLY.title(true));
        assertEquals("Eva needs your decision",EvaTaskNotice.Kind.REVIEW.title(true));
        assertNotEquals(EvaTaskNotice.Kind.PUBLISHED.title(true),EvaTaskNotice.Kind.REPLY.title(true));
    }
}
