package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.assertEquals;

public final class AssistantPromptTest {
    @Test public void refusesEmptyAndOversizedInput() {
        assertEquals("", AssistantPrompt.normalize(null));
        assertEquals("", AssistantPrompt.normalize("   "));
        assertEquals("", AssistantPrompt.normalize("я".repeat(9000)));
    }

    @Test public void preservesSpokenTextWithoutChangingTheRequest() {
        assertEquals("Ева, проверь проект", AssistantPrompt.normalize("  Ева, проверь проект  "));
        assertEquals("Hello", AssistantPrompt.normalize("Hello"));
    }
}
