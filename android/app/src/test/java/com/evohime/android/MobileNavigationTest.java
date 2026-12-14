package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class MobileNavigationTest {
    @Test public void evaIsCentralAndExistingPageIdsRemainStable(){
        int[] order=MobileNavigation.order();
        assertArrayEquals(new int[]{1,2,0,3,4},order);
        String[] labels={"Ева","Улей","Агенты","Модули","Настройки"};
        boolean[] seen=new boolean[labels.length];
        for(int page:order){
            assertFalse(seen[page]);seen[page]=true;
            assertEquals(labels[page],MobileNavigation.label(page));
            assertEquals(page==0,MobileNavigation.isPrimary(page));
        }
        assertTrue(MobileNavigation.isPrimary(order[2]));
        order[2]=4;
        assertEquals(0,MobileNavigation.order()[2]);
    }
}
