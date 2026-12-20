package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class MobileNavigationTest {
    @Test public void visibleTabsExcludeRetiredModulesAndKeepStableIds(){
        int[] order=MobileNavigation.order();
        assertArrayEquals(new int[]{1,2,0,5,4},order);
        assertEquals("Чаты",MobileNavigation.label(order[2]));
        assertEquals("Задачи",MobileNavigation.label(order[3]));
        for(int page:order)assertEquals(page,MobileNavigation.restorePage(page));
        assertEquals("Настройки",MobileNavigation.label(4));
        for(int page:order)assertEquals(page==0,MobileNavigation.isPrimary(page));
        assertTrue(MobileNavigation.isPrimary(order[2]));
        order[2]=4;
        assertEquals(0,MobileNavigation.order()[2]);
    }
    @Test public void legacyModulesPageRestoresToSettings(){
        assertEquals(4,MobileNavigation.restorePage(3));
        assertEquals(4,MobileNavigation.restorePage(4));
        assertEquals(0,MobileNavigation.restorePage(-1));
        assertEquals(0,MobileNavigation.restorePage(99));
        assertEquals(2,MobileNavigation.restorePage(2));
    }
}
