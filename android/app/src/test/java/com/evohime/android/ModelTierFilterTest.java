package com.evohime.android;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import java.util.Arrays;
import java.util.Collections;

import org.junit.Test;

public final class ModelTierFilterTest {
    @Test
    public void liteRouterComposerIncludesKnownFreeSuffixesAndMetadata() {
        assertEquals(Arrays.asList("vendor/a:free", "vendor/b@free", "metadata-only"),
                ModelTierFilter.search(Arrays.asList("vendor/a:free", "vendor/b@free", "metadata-only", "paid"),
                        RouterProvider.LITEROUTER, Collections.singleton("metadata-only"), ModelTierFilter.MenuTier.FREE, ""));
    }
    @Test
    public void unoRouterComposerPaidFilterExcludesBothFreeSuffixes() {
        assertEquals(Collections.singletonList("paid"),
                ModelTierFilter.search(Arrays.asList("vendor/free:free", "vendor/free@free", "paid"),
                        RouterProvider.UNOROUTER, Collections.emptySet(), ModelTierFilter.MenuTier.PAID, ""));
    }
    @Test
    public void deepSeekComposerDoesNotInferFreeFromSuffix() {
        assertEquals(Arrays.asList("vendor/model:free", "vendor/model:free-preview"),
                ModelTierFilter.search(Arrays.asList("vendor/model:free", "vendor/model:free-preview"),
                        RouterProvider.DEEPSEEK, Collections.emptySet(), ModelTierFilter.MenuTier.PAID, ""));
        assertTrue(ModelTierFilter.search(Arrays.asList("vendor/model:free"), RouterProvider.DEEPSEEK,
                Collections.emptySet(), ModelTierFilter.MenuTier.FREE, "").isEmpty());
    }
    @Test
    public void keyStateExplainsThatTheSavedValueIsNotShownAgain() {
        assertEquals(
                "API-ключ сохранён в Android Keystore.",
                ProviderKeyStatus.label(true, false));
        assertEquals(
                "Новый ключ введён, но ещё не сохранён. Нажмите «Сохранить ключ».",
                ProviderKeyStatus.label(true, true));
        assertEquals(
                "API-ключ не сохранён. Введите его и нажмите «Сохранить ключ».",
                ProviderKeyStatus.label(false, false));
    }
    @Test
    public void composerSearchPreservesProviderIdsAndSupportsAllTiers() {
        java.util.List<String> ids=Arrays.asList("vendor/Alpha:free","vendor/alpha-pro","other:free");
        assertEquals(Collections.singletonList("vendor/Alpha:free"),
                ModelTierFilter.search(ids,RouterProvider.LITEROUTER,Collections.emptySet(),ModelTierFilter.MenuTier.FREE," ALPHA "));
        assertEquals(Arrays.asList("vendor/Alpha:free","vendor/alpha-pro"),
                ModelTierFilter.search(ids,RouterProvider.LITEROUTER,Collections.emptySet(),ModelTierFilter.MenuTier.ALL,"alpha"));
        assertTrue(ModelTierFilter.search(ids,RouterProvider.LITEROUTER,Collections.emptySet(),ModelTierFilter.MenuTier.ALL,"missing").isEmpty());
    }
    @Test
    public void composerRoutMyFilterUsesProviderMetadataRatherThanSuffix() {
        java.util.List<String> ids=Arrays.asList("free-by-metadata","paid:free");
        java.util.Set<String> free=Collections.singleton("free-by-metadata");
        assertEquals(Collections.singletonList("free-by-metadata"),
                ModelTierFilter.search(ids,RouterProvider.ROUTMY,free,ModelTierFilter.MenuTier.FREE,""));
        assertEquals(Collections.singletonList("paid:free"),
                ModelTierFilter.search(ids,RouterProvider.ROUTMY,free,ModelTierFilter.MenuTier.PAID,""));
    }
    @Test
    public void composerOnlyShowsPriceDetailForMixedCatalog() {
        assertEquals("",ModelTierFilter.menuDetail(true,ModelTierFilter.MenuTier.FREE));
        assertEquals("",ModelTierFilter.menuDetail(false,ModelTierFilter.MenuTier.PAID));
        assertEquals("Бесплатная",ModelTierFilter.menuDetail(true,ModelTierFilter.MenuTier.ALL));
        assertEquals("Платная",ModelTierFilter.menuDetail(false,ModelTierFilter.MenuTier.ALL));
    }
}
