package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class SettingsPresentationTest {
    @Test public void cityLabelsUseCorrectRussianPlural(){
        assertEquals("0 городов",SettingsPresentation.cityCount(0));
        assertEquals("1 город",SettingsPresentation.cityCount(1));
        assertEquals("3 города",SettingsPresentation.cityCount(3));
        assertEquals("11 городов",SettingsPresentation.cityCount(11));
        assertEquals("21 город",SettingsPresentation.cityCount(21));
        assertEquals("24 города",SettingsPresentation.cityCount(24));
    }
    @Test public void moduleTitlesPreserveUnknownIdentifiers(){
        assertEquals("Голос и медиа",SettingsPresentation.moduleTitle("media-voice"));
        assertEquals("Рабочие процессы",SettingsPresentation.moduleTitle("workflow-engine"));
        assertEquals("future-module",SettingsPresentation.moduleTitle("future-module"));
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
