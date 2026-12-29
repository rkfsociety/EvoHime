package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public final class AssistantProfileTest {
    @Test public void defaultFollowsChatAndExplicitChoiceIsIndependent(){
        AssistantProfile inherited=AssistantProfile.resolve("","","off",RouterProvider.UNOROUTER,"global:free",ChatEffort.HIGH);
        assertFalse(inherited.independent);
        assertEquals(RouterProvider.UNOROUTER,inherited.provider);
        assertEquals("global:free",inherited.model);
        assertEquals(ChatEffort.HIGH,inherited.effort);
        AssistantProfile own=AssistantProfile.resolve("deepseek"," own ","low",RouterProvider.UNOROUTER,"global:free",ChatEffort.HIGH);
        assertTrue(own.independent);
        assertEquals(RouterProvider.DEEPSEEK,own.provider);
        assertEquals("own",own.model);
        assertEquals(ChatEffort.LOW,own.effort);
        assertEquals("",AssistantProfile.resolve("routmy","","auto",RouterProvider.UNOROUTER,"global:free",ChatEffort.HIGH).model);
        assertEquals("",AssistantProfile.resolve("unknown-provider","paid","auto",RouterProvider.LITEROUTER,"other",ChatEffort.HIGH).model);
    }
    @Test public void fastModeOnlyDisablesDeveloperUtilities(){
        assertFalse(AssistantProfile.useDeveloperTools(true));
        assertTrue(AssistantProfile.useDeveloperTools(false));
        assertNotEquals(AssistantProfile.QUICK,AssistantProfile.PUBLIC_SEARCH);
    }
    @Test public void recognitionLanguageIsBounded(){
        assertTrue(AssistantProfile.validLanguage(""));
        assertTrue(AssistantProfile.validLanguage("ru-RU"));
        assertTrue(AssistantProfile.validLanguage("en-US"));
        assertTrue(AssistantProfile.validLanguage("de-DE"));
        assertFalse(AssistantProfile.validLanguage("arbitrary"));
    }
}
