package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class BackgroundWorkTest {
    @Test public void activeWorkersKeepServiceAliveUntilLastCompletion(){
        BackgroundWork work=new BackgroundWork();
        assertFalse(work.hasWork());
        BackgroundWork.Lease first=work.begin(),second=work.begin();
        assertEquals(2,work.count());
        first.close();
        assertTrue(work.hasWork());
        first.close();
        assertEquals(1,work.count());
        second.close();
        assertFalse(work.hasWork());
    }

    @Test public void queueHandoffKeepsWorkerCountPositive(){
        BackgroundWork work=new BackgroundWork();
        BackgroundWork.Lease current=work.begin();
        BackgroundWork.Lease next=work.begin();
        current.close();
        assertEquals(1,work.count());
        next.close();
        assertEquals(0,work.count());
        next.close();
        assertEquals(0,work.count());
    }
}
