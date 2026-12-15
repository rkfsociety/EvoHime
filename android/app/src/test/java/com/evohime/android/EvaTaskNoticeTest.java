package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class EvaTaskNoticeTest {
    @Test public void noticesAreScopedToTurnAndChat(){
        assertNotEquals(EvaTaskNotice.tag("a","1"),EvaTaskNotice.tag("a","2"));
        assertNotEquals(EvaTaskNotice.tag("a","1"),EvaTaskNotice.tag("b","1"));
    }
    @Test public void answersAndApprovalAreNotClaimedAsPublished(){
        assertEquals("Ева ответила",EvaTaskNotice.Kind.REPLY.title);
        assertEquals("Еве нужно ваше решение",EvaTaskNotice.Kind.REVIEW.title);
        assertNotEquals(EvaTaskNotice.Kind.PUBLISHED.title,EvaTaskNotice.Kind.REPLY.title);
    }
}
