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
    @Test public void companionUsesSeparateResponsiveStageWithoutStealingInputWidth(){
        assertEquals(120,ChatSurfacePresentation.companionSize(360,640,56,true,false,true));
        assertEquals(48,ChatSurfacePresentation.companionSize(360,640,56,false,false,true));
        assertEquals(68,ChatSurfacePresentation.companionSize(720,840,84,false,false,true));
        assertEquals(0,ChatSurfacePresentation.companionSize(360,420,56,false,false,true));
        assertEquals(0,ChatSurfacePresentation.companionSize(360,640,56,true,true,true));
        assertEquals(0,ChatSurfacePresentation.companionSize(240,640,56,true,false,true));
        assertEquals(0,ChatSurfacePresentation.companionSize(360,640,56,true,false,false));
        assertEquals(140,ChatSurfacePresentation.companionSize(280,640,100,true,false,true));
    }
    @Test public void activityBubbleIsScopedAndStillReachableWithoutAvatar(){
        assertTrue(ChatSurfacePresentation.showActivityBubble(true,true,true));
        assertFalse(ChatSurfacePresentation.showActivityBubble(true,false,true));
        assertFalse(ChatSurfacePresentation.showActivityBubble(true,true,false));
        assertFalse(ChatSurfacePresentation.showActivityBubble(false,true,true));
        assertTrue(ChatSurfacePresentation.showCompanionStage(true,false,true));
        assertTrue(ChatSurfacePresentation.showCompanionStage(true,true,false));
        assertFalse(ChatSurfacePresentation.showCompanionStage(true,false,false));
        assertFalse(ChatSurfacePresentation.showCompanionStage(false,true,true));
    }
    @Test public void inlineJournalKeepsSpaceForTranscriptAndComposer(){
        assertEquals(240,ChatSurfacePresentation.journalMaxHeightDp(800));
        assertEquals(120,ChatSurfacePresentation.journalMaxHeightDp(360));
        assertEquals(60,ChatSurfacePresentation.journalMaxHeightDp(180));
        assertEquals(48,ChatSurfacePresentation.journalMaxHeightDp(0));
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
