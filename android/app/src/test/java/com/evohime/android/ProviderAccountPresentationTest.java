package com.evohime.android;

import org.json.JSONObject;
import org.junit.Test;
import static org.junit.Assert.*;

public class ProviderAccountPresentationTest {
    @Test public void actualBalancesAndKeyQuotaAreDistinct() throws Exception{
        String balance=ProviderAccountPresentation.format(RouterProvider.DEEPSEEK,new JSONObject("{\"kind\":\"deepseek\",\"available\":true,\"balances\":[{\"currency\":\"USD\",\"total\":\"0.25\"}]}"),false);
        assertTrue(balance.contains("0.25 USD"));
        String quota=ProviderAccountPresentation.format(RouterProvider.UNOROUTER,new JSONObject("{\"kind\":\"unorouter\",\"unlimited\":false,\"remaining\":268100,\"granted\":500000,\"used\":231900}"),true);
        assertTrue(quota.contains("Key quota"));
        assertTrue(quota.contains("268100 / 500000"));
        assertFalse(quota.contains("Balance"));
        assertFalse(ProviderAccountPresentation.supportsSnapshot(RouterProvider.ROUTMY));
        assertEquals("https://rout.my/dashboard",ProviderAccountPresentation.cabinet(RouterProvider.ROUTMY));
    }
    @Test(expected=IllegalArgumentException.class) public void wrongProviderDataIsNeverRendered() throws Exception{
        ProviderAccountPresentation.format(RouterProvider.DEEPSEEK,new JSONObject("{\"kind\":\"unorouter\"}"),false);
    }
}
