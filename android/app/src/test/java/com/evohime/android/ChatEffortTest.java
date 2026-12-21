package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ChatEffortTest {
    @Test public void allGatewayLevelsRoundTrip(){
        for(ChatEffort value:ChatEffort.values())assertSame(value,ChatEffort.fromId(value.id));
        assertEquals("off",ChatEffort.OFF.id);assertEquals("medium",ChatEffort.MEDIUM.id);
        assertEquals("high",ChatEffort.HIGH.id);
        assertEquals("max",ChatEffort.MAX.id);
    }
    @Test public void missingOrUnknownPreferenceDefaultsToAuto(){
        assertSame(ChatEffort.AUTO,ChatEffort.fromId(null));
        assertSame(ChatEffort.AUTO,ChatEffort.fromId("unknown"));
    }
}
