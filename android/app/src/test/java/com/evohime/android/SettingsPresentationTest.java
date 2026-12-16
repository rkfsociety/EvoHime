package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class SettingsPresentationTest {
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
