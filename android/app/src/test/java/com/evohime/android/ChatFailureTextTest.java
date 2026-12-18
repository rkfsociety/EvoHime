package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ChatFailureTextTest {
    @Test public void blankFailureUsesReadableFallback(){
        assertEquals(ChatFailureText.describe(null),ChatFailureText.describe(" \t\n"));
        assertEquals(ChatFailureText.describe(null),ChatFailureText.describe(""));
    }
    @Test public void genericProviderFailureDoesNotInventCause(){
        String text=ChatFailureText.describe("Ошибка провайдера: provider_api");
        assertTrue(text.contains("Точная причина неизвестна"));
        assertTrue(text.contains("расходовать токены"));
        assertFalse(text.contains("provider_api"));
        assertEquals("Сессия истекла",ChatFailureText.describe("Сессия истекла"));
        assertFalse(ChatFailureText.describe(null).isEmpty());
    }
}
