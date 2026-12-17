package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public final class AssistantPhoneActionsTest {
    @Test public void onlyDirectUtterancesEnterTheCommandParser(){
        assertEquals("Ева Открой камеру",AssistantPhoneActions.commandInput("Открой камеру"));
        assertEquals("Ева, открой Telegram",AssistantPhoneActions.commandInput("Ева, открой Telegram"));
        assertEquals("",AssistantPhoneActions.commandInput("Как открыть камеру?"));
        assertEquals("",AssistantPhoneActions.commandInput("Скажи Ева открой камеру"));
        assertEquals("",AssistantPhoneActions.commandInput(" "));
    }
    @Test public void appLabelComparisonDoesNotUseSubstringsOrUris(){
        assertEquals("wi fi",AssistantPhoneActions.normalizedLabel("Wi-Fi"));
        assertEquals("елка",AssistantPhoneActions.normalizedLabel("Ёлка"));
        assertEquals("android.settings.WIFI_SETTINGS",AssistantPhoneActions.systemAction("wi fi"));
        assertEquals("",AssistantPhoneActions.systemAction("wifi malicious"));
        assertEquals("",AssistantPhoneActions.systemAction("https://example.com"));
    }
}
