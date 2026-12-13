package com.evohime.android;
import org.junit.Test;
import static org.junit.Assert.*;
import java.util.Collections;
public class RouterProviderTest {
    @Test public void settingsAreIndependentAndLegacyModelIsPreserved(){
        assertEquals("model",RouterProvider.LITEROUTER.modelPref());
        assertNotEquals(RouterProvider.ROUTMY.modelPref(),RouterProvider.UNOROUTER.modelPref());
        assertEquals(RouterProvider.LITEROUTER,RouterProvider.fromId("unknown"));
    }
    @Test public void freeClassificationUsesProviderRules(){
        assertTrue(RouterProvider.ROUTMY.isFree("vendor/model",Collections.singleton("vendor/model")));
        assertFalse(RouterProvider.ROUTMY.isFree("vendor/model:free",Collections.emptySet()));
        assertTrue(RouterProvider.UNOROUTER.isFree("model:free",Collections.emptySet()));
    }
}
