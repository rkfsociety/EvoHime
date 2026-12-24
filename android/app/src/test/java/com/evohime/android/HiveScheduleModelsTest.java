package com.evohime.android;

import java.util.Arrays;
import java.util.Collections;
import org.junit.Test;
import static org.junit.Assert.*;

public class HiveScheduleModelsTest {
    @Test public void routeChoiceIsIndependentAndRejectsLateCatalog(){
        ProviderSelection chat=new ProviderSelection(RouterProvider.LITEROUTER,RouterProvider.LITEROUTER);
        HiveScheduleModels state=new HiveScheduleModels(chat.chat(),"glm:free");
        int old=state.begin();
        assertEquals("glm:free",state.modelAt(1));
        state.change(RouterProvider.ROUTMY,"");
        assertFalse(state.apply(RouterProvider.LITEROUTER,old,Arrays.asList("foreign:free"),Collections.emptySet()));
        assertEquals("",state.modelAt(1));
        int current=state.begin();
        assertTrue(state.apply(RouterProvider.ROUTMY,current,Arrays.asList("paid/model","free/model","free/model"),Collections.singleton("free/model")));
        assertEquals(Arrays.asList("","free/model","paid/model"),state.ids());
        assertEquals(RouterProvider.LITEROUTER,chat.chat());
        assertEquals(RouterProvider.LITEROUTER,chat.settings());
        assertEquals("free/model",state.modelAt(state.position("free/model")));
        state.close();
        assertFalse(state.apply(RouterProvider.ROUTMY,current,Arrays.asList("expired"),Collections.emptySet()));
    }

    @Test public void unknownOrRemovedModelNeverSelectsAnotherAutomatically(){
        HiveScheduleModels state=new HiveScheduleModels(RouterProvider.DEEPSEEK,"old");
        int request=state.begin();
        assertTrue(state.apply(RouterProvider.DEEPSEEK,request,Arrays.asList("new","  "," invalid"),Collections.emptySet()));
        assertEquals(0,state.position("old"));
        assertEquals("",state.modelAt(0));
        assertEquals("",state.modelAt(-1));
        assertEquals("",state.modelAt(99));
        assertEquals("new",state.modelAt(1));
    }
}
