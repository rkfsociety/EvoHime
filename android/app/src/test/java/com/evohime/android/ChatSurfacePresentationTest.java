package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ChatSurfacePresentationTest {
    @Test public void modelSelectorsReflowForNarrowScreensAndLargeText(){
        assertFalse(ChatSurfacePresentation.stackModelOptions(360,1f));
        assertTrue(ChatSurfacePresentation.stackModelOptions(320,1f));
        assertTrue(ChatSurfacePresentation.stackModelOptions(360,1.3f));
        assertFalse(ChatSurfacePresentation.stackModelOptions(480,1.3f));
    }
    @Test public void activitySummaryKeepsUncertaintyAndExpandsHistory(){
        assertEquals(1,ChatSurfacePresentation.visibleActivityRows(false));
        assertEquals(3,ChatSurfacePresentation.visibleActivityRows(true));
        assertEquals("",ChatSurfacePresentation.compactUsage(""));
        assertEquals("Запросов модели: 2 · Токены: 42 (неполные данные)\nСтоимость неизвестна · неполные данные",
            ChatSurfacePresentation.compactUsage("Запросов модели: 2\nТокены: 42 (неполные данные)\nВход: 30 · выход: 12\nКеш: нет данных\nСтоимость неизвестна · неполные данные"));
    }
    @Test public void jumpAppearsOnlyWhenFarFromLatestAndMenuClosed(){
        assertFalse(ChatSurfacePresentation.showJump(false,0,64));
        assertFalse(ChatSurfacePresentation.showJump(false,64,64));
        assertTrue(ChatSurfacePresentation.showJump(false,65,64));
        assertFalse(ChatSurfacePresentation.showJump(true,1000,64));
        assertFalse(ChatSurfacePresentation.showJump(false,-1,64));
    }
}
