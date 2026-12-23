package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class LiteRouterKeysTest {
    @Test public void namesAreTrimmedAndBounded(){
        assertEquals("Работа",LiteRouterKeys.normalizeName("  Работа  "));
        assertEquals("",LiteRouterKeys.normalizeName(null));
        assertNull(LiteRouterKeys.normalizeName("bad\nname"));
        assertNull(LiteRouterKeys.normalizeName("x".repeat(81)));
    }
    @Test public void displayFallsBackToNumberedLabel(){
        assertEquals("Работа",LiteRouterKeys.displayName("Работа","lr_1",0));
        assertEquals("Ключ 2",LiteRouterKeys.displayName("","lr_2",1));
        assertEquals("Основной ключ",LiteRouterKeys.displayName(null,"key",0));
    }
    @Test public void namedConnectionUsesOneEditorAndLocalizedFallbacks(){
        assertEquals("Primary key",LiteRouterKeys.displayName(null,"key",0,true));
        assertEquals("Key 2",LiteRouterKeys.displayName("","lr_2",1,true));
        assertEquals("Работа",LiteRouterKeys.displayName("Работа","lr_2",1,true));
        for(RouterProvider provider:RouterProvider.values())
            assertEquals(provider==RouterProvider.LITEROUTER,ProviderKeyStatus.usesNamedKeys(provider));
    }
    @Test public void slotsOnlyAcceptSafeIdentifiers(){
        assertTrue(LiteRouterKeys.validSlot("lr_123"));
        assertTrue(LiteRouterKeys.validSlot("key"));
        assertFalse(LiteRouterKeys.validSlot("../secret"));
        assertFalse(LiteRouterKeys.validSlot(""));
    }
    @Test public void accountResponseIsBoundToRequestSlotAndCredentialRevision(){
        assertTrue(LiteRouterKeys.currentRequest(2,2,"key","iv2","key","iv2"));
        assertFalse(LiteRouterKeys.currentRequest(1,2,"key","iv2","key","iv2"));
        assertFalse(LiteRouterKeys.currentRequest(2,2,"key","iv2","lr_other","iv2"));
        assertFalse(LiteRouterKeys.currentRequest(2,2,"key","iv1","key","iv2"));
        assertFalse(LiteRouterKeys.currentRequest(2,2,"key","","key",""));
    }
}
