package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ChatSurfacePresentationTest {
    @Test public void jumpAppearsOnlyWhenFarFromLatestAndMenuClosed(){
        assertFalse(ChatSurfacePresentation.showJump(false,0,64));
        assertFalse(ChatSurfacePresentation.showJump(false,64,64));
        assertTrue(ChatSurfacePresentation.showJump(false,65,64));
        assertFalse(ChatSurfacePresentation.showJump(true,1000,64));
        assertFalse(ChatSurfacePresentation.showJump(false,-1,64));
    }
}
