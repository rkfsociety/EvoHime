package com.evohime.android;

import org.json.JSONObject;
import org.junit.Test;
import static org.junit.Assert.*;

public class MobileContextPresentationTest {
    @Test public void actualAndCategoriesUseSameBudget() throws Exception {
        JSONObject data=new JSONObject("{\"input_tokens\":9440,\"estimated_tokens\":28010,\"categories\":{\"files\":18200,\"messages\":9810}}");
        assertEquals(9440,MobileContextPresentation.current(data));
        long sum=0;for(MobileContextPresentation.Row row:MobileContextPresentation.rows(data))sum+=row.tokens;
        assertEquals(9440,sum);
        assertTrue(MobileContextPresentation.actual(data));
    }
    @Test public void partialAndUnknownStayExplicit() throws Exception {
        JSONObject data=new JSONObject("{\"estimated_tokens\":100,\"categories\":{\"files\":60}}");
        assertFalse(MobileContextPresentation.actual(data));
        assertEquals("unallocated",MobileContextPresentation.rows(data).get(1).key);
        assertEquals(40,MobileContextPresentation.rows(data).get(1).tokens);
        assertTrue(MobileContextPresentation.rows(new JSONObject()).isEmpty());
    }
}
