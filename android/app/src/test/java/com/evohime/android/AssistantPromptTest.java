package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.assertEquals;

public final class AssistantPromptTest {
    @Test public void acceptsNativeVoiceReplyWithRealLineFeed() {
        assertEquals("Ева, привет", AssistantPrompt.preparedText("OK\nЕва, привет"));
        assertEquals("Ответ\nВторая строка", AssistantPrompt.preparedText("OK\nОтвет\nВторая строка"));
    }

    @Test public void rejectsMalformedOrFailedVoiceReplies() {
        assertEquals("", AssistantPrompt.preparedText(null));
        assertEquals("", AssistantPrompt.preparedText("OK\\nЕва"));
        assertEquals("", AssistantPrompt.preparedText("ERR\nVoice permission denied"));
        assertEquals("", AssistantPrompt.preparedText("OK"));
        assertEquals("", AssistantPrompt.preparedText("OK\n   "));
    }

    @Test public void refusesEmptyAndOversizedInput() {
        assertEquals("", AssistantPrompt.normalize(null));
        assertEquals("", AssistantPrompt.normalize("   "));
        assertEquals("", AssistantPrompt.normalize("я".repeat(9000)));
    }

    @Test public void preservesShortUnicodeAssistantCommands() {
        assertEquals("Ева, открой приложение", AssistantPrompt.normalize("  Ева, открой приложение  "));
        assertEquals("Привет", AssistantPrompt.normalize("Привет"));
    }

    @Test public void preservesSpokenTextWithoutChangingTheRequest() {
        assertEquals("Ева, проверь проект", AssistantPrompt.normalize("  Ева, проверь проект  "));
        assertEquals("Hello", AssistantPrompt.normalize("Hello"));
    }
}
