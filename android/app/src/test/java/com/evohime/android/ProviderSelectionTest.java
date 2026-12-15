package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ProviderSelectionTest {
    @Test public void settingsSelectionDoesNotChangeChatRoute(){
        ProviderSelection state=new ProviderSelection(RouterProvider.UNOROUTER,RouterProvider.UNOROUTER);
        assertTrue(state.selectSettings(RouterProvider.LITEROUTER));
        assertEquals(RouterProvider.UNOROUTER,state.chat());
        assertFalse(state.affectsChatCatalog(state.settings()));
        assertEquals("model_unorouter",state.chat().modelPref());
    }
    @Test public void changingChatRouteDoesNotMoveSettingsEditor(){
        ProviderSelection state=new ProviderSelection(RouterProvider.UNOROUTER,RouterProvider.LITEROUTER);
        assertTrue(state.selectChat(RouterProvider.ROUTMY));
        assertEquals(RouterProvider.LITEROUTER,state.settings());
        assertFalse(state.affectsChatCatalog(state.settings()));
        assertTrue(state.affectsChatCatalog(RouterProvider.ROUTMY));
    }
}
