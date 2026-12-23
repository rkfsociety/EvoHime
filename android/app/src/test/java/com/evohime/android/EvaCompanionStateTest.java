package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class EvaCompanionStateTest {
    @Test public void speechDistinguishesActiveAndImportantStateChanges(){
        assertFalse(EvaCompanionState.IDLE.announces());
        assertTrue(EvaCompanionState.THINKING.announces());
        assertFalse(EvaCompanionState.THINKING.importantSpeech());
        assertTrue(EvaCompanionState.HIVE.announces());
        assertTrue(EvaCompanionState.WAITING.importantSpeech());
        assertTrue(EvaCompanionState.SUCCESS.importantSpeech());
        assertTrue(EvaCompanionState.ERROR.importantSpeech());
        assertTrue(EvaCompanionState.OFFLINE.importantSpeech());
    }
    @Test public void actualProgressSelectsPoseWithoutFakeSuccess(){
        assertEquals(EvaCompanionState.THINKING,EvaCompanionState.progress(EvaCompanionState.IDLE,"accepted",""));
        assertEquals(EvaCompanionState.HIVE,EvaCompanionState.progress(EvaCompanionState.THINKING,"tool_start","hive_delegate|read"));
        assertEquals(EvaCompanionState.WORKING,EvaCompanionState.progress(EvaCompanionState.THINKING,"tool_start","github_read|file"));
        assertEquals(EvaCompanionState.WORKING,EvaCompanionState.progress(EvaCompanionState.WORKING,"tool_error",""));
        assertEquals(EvaCompanionState.WAITING,EvaCompanionState.progress(EvaCompanionState.WORKING,"prepared",""));
        assertEquals(EvaCompanionState.WORKING,EvaCompanionState.progress(EvaCompanionState.WORKING,"unknown",""));
    }
}
