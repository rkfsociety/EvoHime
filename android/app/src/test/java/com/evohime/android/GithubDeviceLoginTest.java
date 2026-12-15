package com.evohime.android;
import org.junit.Test;
import static org.junit.Assert.*;
public class GithubDeviceLoginTest {
    @Test public void oauthRequestsWorkflowScope(){
        assertEquals("repo workflow",GithubDeviceLogin.OAUTH_SCOPES);
    }
    @Test public void configurationRejectsMissingOrInjectedClientId(){
        assertFalse(GithubDeviceLogin.configured(""));
        assertFalse(GithubDeviceLogin.configured("abc\";evil"));
        assertTrue(GithubDeviceLogin.configured("Ov23li1234567890"));
    }
    @Test public void refreshUsesFiveMinuteSafetyWindow(){
        GithubDeviceLogin.Tokens t=new GithubDeviceLogin.Tokens("access","refresh",1000000,2000000);
        assertFalse(t.needsRefresh(699999));
        assertTrue(t.needsRefresh(700000));
        assertTrue(t.canRefresh(1999999));
        assertFalse(t.canRefresh(2000000));
    }
    @Test public void legacyTokenDoesNotRefresh(){
        GithubDeviceLogin.Tokens t=new GithubDeviceLogin.Tokens("access","",0,0);
        assertFalse(t.needsRefresh(Long.MAX_VALUE));
        assertFalse(t.canRefresh(1));
    }
    @Test public void expiryConversionRejectsInvalidDurations()throws Exception{
        assertEquals(28801000L,GithubDeviceLogin.Tokens.deadline(1000,28800));
        for(long seconds:new long[]{-1,0,Long.MAX_VALUE}){
            try{GithubDeviceLogin.Tokens.deadline(1000,seconds);fail("invalid duration");}
            catch(java.io.IOException expected){}
        }
    }
    @Test public void validatesUserCode(){
        assertTrue(GithubDeviceLogin.validCode("ABCD-1234"));
        assertFalse(GithubDeviceLogin.validCode("https://example.com"));
    }
}
