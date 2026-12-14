package com.evohime.android;
import org.junit.Test;
import static org.junit.Assert.*;
public class GithubDeviceLoginTest {
    @Test public void configurationRejectsMissingOrInjectedClientId(){
        assertFalse(GithubDeviceLogin.configured(""));
        assertFalse(GithubDeviceLogin.configured("abc\";evil"));
        assertTrue(GithubDeviceLogin.configured("Ov23li1234567890"));
    }
    @Test public void validatesUserCode(){
        assertTrue(GithubDeviceLogin.validCode("ABCD-1234"));
        assertFalse(GithubDeviceLogin.validCode("https://example.com"));
    }
}
