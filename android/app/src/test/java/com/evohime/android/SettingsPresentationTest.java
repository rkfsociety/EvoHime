package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class SettingsPresentationTest {
    @Test public void projectChatCounts(){
        assertEquals("0 чатов",SettingsPresentation.chatCount(0));
        assertEquals("12 чатов",SettingsPresentation.chatCount(12));
        assertEquals("21 чат",SettingsPresentation.chatCount(21));
        assertEquals("23 чата",SettingsPresentation.chatCount(23));
    }
    @Test public void hiveSystemNamesAreDisplayOnlyAndLocalized(){
        assertEquals("Архитектор системы",SettingsPresentation.hiveAgentName("Архитектор города",false));
        assertEquals("System architect",SettingsPresentation.hiveAgentName("City Architect",true));
        assertEquals("System architect",SettingsPresentation.hiveAgentName("Архитектор системы",true));
        assertEquals("Архитектор города N",SettingsPresentation.hiveAgentName("Архитектор города N",false));
        assertEquals("Главная система",SettingsPresentation.hiveSystemFallback(true,false));
        assertEquals("System",SettingsPresentation.hiveSystemFallback(false,true));
    }
    @Test public void chatLabelsUseCorrectRussianPluralForTeenExceptions(){
        assertEquals("1 чат",SettingsPresentation.chatCount(1));
        assertEquals("2 чата",SettingsPresentation.chatCount(2));
        assertEquals("5 чатов",SettingsPresentation.chatCount(5));
        assertEquals("11 чатов",SettingsPresentation.chatCount(11));
        assertEquals("14 чатов",SettingsPresentation.chatCount(14));
        assertEquals("101 чат",SettingsPresentation.chatCount(101));
        assertEquals("114 чатов",SettingsPresentation.chatCount(114));
    }
    @Test public void moduleTitlesPreserveUnknownIdentifiers(){
        assertEquals("Голос и медиа",SettingsPresentation.moduleTitle("media-voice"));
        assertEquals("Рабочие процессы",SettingsPresentation.moduleTitle("workflow-engine"));
        assertEquals("future-module",SettingsPresentation.moduleTitle("future-module"));
    }
    @Test public void evaluateModuleKeepsItsDisplayTitle(){
        assertEquals("Оценка и ревью",SettingsPresentation.moduleTitle("evals"));
    }
    @Test public void emptyProjectDoesNotHideArchivedChats(){
        assertTrue(SettingsPresentation.showEmptyProject(0,0));
        assertFalse(SettingsPresentation.showEmptyProject(1,0));
        assertFalse(SettingsPresentation.showEmptyProject(0,1));
    }
    @Test public void moduleIconsHaveStableFallback(){
        assertEquals(11,SettingsPresentation.moduleIcon("media-voice"));
        assertEquals(14,SettingsPresentation.moduleIcon("model-router"));
        assertEquals(3,SettingsPresentation.moduleIcon("unknown-module"));
    }
    @Test public void ordinaryScreensOnlyShowActionableAvailability(){
        assertEquals("",SettingsPresentation.coreUserIssue(1));
        assertEquals("Ева временно недоступна",SettingsPresentation.coreUserIssue(0));
        assertEquals("Ева временно недоступна",SettingsPresentation.coreUserIssue(-1));
    }
    @Test public void emptyAgentsDoesNotMisrepresentDispatch(){
        assertEquals("Начните сообщение с /team, чтобы подключить специалистов.",SettingsPresentation.emptyAgentsHint(true));
        assertEquals("Команда временно недоступна.",SettingsPresentation.emptyAgentsHint(false));
    }
    @Test public void tilesRespectScreenWidthAndLargeText(){
        assertEquals(1,SettingsPresentation.moduleColumns(320,1f));
        assertEquals(2,SettingsPresentation.moduleColumns(360,1f));
        assertEquals(1,SettingsPresentation.moduleColumns(400,1.3f));
        assertEquals(2,SettingsPresentation.moduleColumns(600,1.15f));
    }
    @Test public void providerSummaryReflectsSavedStatus(){
        assertEquals("LiteRouter · ключ сохранён",SettingsPresentation.providerSummary("literouter",true));
        assertEquals("UnoRouter · нужен ключ",SettingsPresentation.providerSummary("unorouter",false));
        assertEquals("rout.my · ключ сохранён",SettingsPresentation.providerSummary("rout.my",true));
    }
}
