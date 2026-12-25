package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ChatFailureTextTest {
    @Test public void hivePublicationOutcomesKeepIndependentVerificationAndCiDistinct(){
        assertTrue(ChatFailureText.describeHivePublication("publication_confirmed_readback_pending",false).contains("проверка файлов ещё не подтверждена"));
        assertTrue(ChatFailureText.describeHivePublication("publication_confirmed_ci_failed",true).contains("CI check failed"));
        assertTrue(ChatFailureText.describeHivePublication("publication_confirmed_ci_pending",true).contains("CI is not confirmed"));
        assertTrue(ChatFailureText.describeHivePublication("publication_uncertain_check_github",true).contains("before resuming"));
        assertFalse(ChatFailureText.describeHivePublication("publication_verified_cycle_incomplete",false).contains("publication_"));
    }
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
