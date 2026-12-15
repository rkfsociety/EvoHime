package com.evohime.android;

import java.util.Map;
import org.junit.Test;
import static org.junit.Assert.*;

public class ProviderRequestIdentityTest {
    @Test public void catalogRequestsIdentifyEvaLikeDesktop(){
        Map<String,String> headers=ProviderRequestIdentity.headers("0.0.63");
        assertEquals(5,headers.size());
        assertEquals("EvoHime/0.0.63 (Android)",headers.get("User-Agent"));
        assertEquals("https://github.com/rkfsociety/EvoHime",headers.get("HTTP-Referer"));
        assertEquals(headers.get("HTTP-Referer"),headers.get("Referer"));
        assertEquals("EvoHime",headers.get("X-Title"));
        assertEquals("EvoHime",headers.get("X-OpenRouter-Title"));
        assertFalse(headers.containsKey("Authorization"));
    }
}
