package com.evohime.android;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import java.util.Arrays;
import java.util.Collections;

import org.junit.Test;

public final class ModelTierFilterTest {
    @Test
    public void freeFilterKeepsOnlyLiteRouterFreeSuffix() {
        assertEquals(
                Arrays.asList("vendor/free-model:free", "vendor/another:free"),
                ModelTierFilter.filter(
                        Arrays.asList("vendor/free-model:free", "vendor/paid-model", "vendor/another:free"),
                        ModelTierFilter.Tier.FREE));
    }

    @Test
    public void paidFilterKeepsModelsWithoutFreeSuffix() {
        assertEquals(
                Collections.singletonList("vendor/paid-model"),
                ModelTierFilter.filter(
                        Arrays.asList("vendor/free-model:free", "vendor/paid-model"),
                        ModelTierFilter.Tier.PAID));
    }

    @Test
    public void freeSuffixMustBeAtTheEndOfTheIdentifier() {
        assertTrue(ModelTierFilter.isFree("vendor/model:free"));
        assertFalse(ModelTierFilter.isFree("vendor/model:free-preview"));
    }

    @Test
    public void keyStateExplainsThatTheSavedValueIsNotShownAgain() {
        assertEquals(
                "API-ключ сохранён в Android Keystore. Пустое поле не удаляет его.",
                ProviderKeyStatus.label(true, false));
        assertEquals(
                "Новый ключ введён, но ещё не сохранён. Нажмите «Сохранить ключ и модель».",
                ProviderKeyStatus.label(true, true));
        assertEquals(
                "API-ключ не сохранён. Введите его и нажмите «Сохранить ключ и модель».",
                ProviderKeyStatus.label(false, false));
    }
}
