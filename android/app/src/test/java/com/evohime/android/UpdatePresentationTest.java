package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public final class UpdatePresentationTest {
    @Test public void historyKeepsOnlyObservedVersionsAndCurrentFirst(){
        assertEquals(java.util.Arrays.asList("0.0.103","0.0.102","0.0.99"),
            UpdatePresentation.historyVersions("0.0.102\n0.0.99\n0.0.102\ninvalid\n0.0.10x","0.0.103"));
        assertEquals(java.util.Collections.singletonList("0.0.103"),UpdatePresentation.historyVersions("","0.0.103"));
    }
    @Test public void historyIsBoundedWithoutPartialVersion(){
        StringBuilder history=new StringBuilder();
        for(int i=1;i<=200;i++)history.append("0.0.").append(i).append('\n');
        assertEquals(100,UpdatePresentation.historyVersions(history.toString(),"0.0.201").size());
    }
    @Test public void notesAreBoundToExactVersion(){
        String source="# 0.0.92\n\n- Новое\n- Ещё\n\n# 0.0.91\n- Старое";
        assertEquals("• Новое\n• Ещё",UpdatePresentation.notes(source,"0.0.92"));
        assertEquals("• Старое",UpdatePresentation.notes(source,"0.0.91"));
        assertEquals("",UpdatePresentation.notes(source,"0.0.9"));
    }
    @Test public void statusDoesNotClaimCurrentOnErrorOrDuringCheck(){
        assertTrue(UpdatePresentation.isCurrent(false,"Установлена последняя версия"));
        assertFalse(UpdatePresentation.isCurrent(true,"Установлена последняя версия"));
        assertEquals(" · 0.0.94 ✓",UpdatePresentation.summary("0.0.94",null,"Установлена последняя версия"));
        assertEquals(" · не проверено",UpdatePresentation.summary("0.0.94",null,"Не удалось проверить обновления"));
        assertEquals(" · 0.0.95 доступна",UpdatePresentation.summary("0.0.94","0.0.95","Скачивание · 68%"));
        assertEquals(" · 0.0.94",UpdatePresentation.summary("0.0.94",null,"Проверка обновлений…"));
    }
    @Test public void updateSummaryUsesAvailabilityBeforePreviousStatus(){
        assertFalse(UpdatePresentation.isCurrent(true,"Установлена последняя версия"));
        assertEquals(" · 0.0.95 доступна",UpdatePresentation.summary("0.0.94","0.0.95","Установлена последняя версия"));
        assertEquals(" · не проверено",UpdatePresentation.summary("0.0.94",null,"Не удалось скачать обновление"));
        assertEquals(" · 0.0.95 доступна",UpdatePresentation.summary("0.0.94","0.0.95","Не удалось скачать обновление"));
    }
    @Test public void sizeUsesActualBytes(){assertEquals("Размер обновления: 2,0 МБ",UpdatePresentation.size(2097152));}
    @Test public void globalBannerIsHiddenWithoutACompatibleUpdateAndUsesExactLocalizedTitle(){
        assertFalse(UpdatePresentation.bannerVisible(false));
        assertTrue(UpdatePresentation.bannerVisible(true));
        for(int page:MobileNavigation.order())assertTrue(UpdatePresentation.bannerVisibleOnPage(true,page));
        assertFalse(UpdatePresentation.bannerVisibleOnPage(false,0));
        assertFalse(UpdatePresentation.bannerVisibleOnPage(true,3));
        assertEquals("Доступно обновление",UpdatePresentation.bannerTitle(false));
        assertEquals("Update available",UpdatePresentation.bannerTitle(true));
        assertEquals("Доступно обновление",UpdatePresentation.bannerAccessibilityLabel("",false));
    }
    @Test public void globalBannerShowsRealDownloadProgressAndRetryError(){
        assertEquals("Загрузка · 68%",UpdatePresentation.bannerStatus("Загрузка APK… 68%",false));
        assertEquals("Downloading · 68%",UpdatePresentation.bannerStatus("Загрузка APK… 68%",true));
        assertEquals("Не удалось загрузить или проверить APK. Повторите попытку.",UpdatePresentation.bannerStatus("Не удалось загрузить или проверить APK. Повторите попытку.",false));
        assertEquals("Failed to download or verify APK. Tap to retry",UpdatePresentation.bannerStatus("Не удалось загрузить или проверить APK. Повторите попытку.",true));
        assertEquals("Не удалось проверить обновления. Повторите попытку чуть позже.",UpdatePresentation.bannerStatus("Не удалось проверить обновления. Повторите попытку чуть позже.",false));
        assertEquals(100,UpdatePresentation.downloadPercent("Загрузка APK… 100%"));
        assertEquals("APK проверен · нажмите для установки",UpdatePresentation.bannerStatus("Обновление готово к установке",false));
        assertEquals("APK verified · tap to install",UpdatePresentation.bannerStatus("Обновление готово к установке",true));
        assertEquals("Завершите текущую работу перед установкой.",UpdatePresentation.bannerStatus("Завершите текущую работу перед установкой.",false));
        assertEquals("Не удалось начать установку. Нажмите для повтора",UpdatePresentation.bannerStatus("Не удалось начать установку. Повторите попытку.",false));
        assertEquals("Failed to start installation. Tap to retry",UpdatePresentation.bannerStatus("Не удалось начать установку. Повторите попытку.",true));
    }
    @Test public void verifiedDownloadUsesExistingInstallPathOnlyForMatchingAvailableRelease() throws Exception{
        String hash="sha256:"+String.join("",java.util.Collections.nCopies(64,"a"));
        AndroidUpdate verified=new AndroidUpdate("0.0.256",123,hash,1,2);
        assertTrue(UpdatePresentation.shouldInstallVerified(new AndroidUpdate("0.0.256",123,hash,3,4),true,verified));
        assertFalse(UpdatePresentation.shouldInstallVerified(null,true,verified));
        assertFalse(UpdatePresentation.shouldInstallVerified(new AndroidUpdate("0.0.257",123,hash),true,verified));
        assertFalse(UpdatePresentation.shouldInstallVerified(verified,false,verified));
        assertFalse(UpdatePresentation.shouldInstallVerified(new AndroidUpdate("0.0.256",124,hash),true,verified));
        assertFalse(UpdatePresentation.shouldInstallVerified(new AndroidUpdate("0.0.256",123,"sha256:"+String.join("",java.util.Collections.nCopies(64,"b"))),true,verified));
    }
}
