package com.evohime.android;
import org.junit.Test;
import static org.junit.Assert.*;

public class ModelCatalogRequestsTest {
    @Test public void replacementInvalidatesOldReplyAndQueuesOneRefresh(){
        ModelCatalogRequests requests=new ModelCatalogRequests();
        int old=requests.begin();
        requests.keyChanged();
        requests.keyChanged();
        assertTrue(requests.busy());
        assertFalse(requests.isCurrent(old));
        assertTrue(requests.finish());
        int current=requests.begin();
        assertTrue(requests.isCurrent(current));
        assertFalse(requests.finish());
        assertFalse(requests.busy());
    }
    @Test public void credentialEditDropsOldReplyWithoutAutomaticallyRefreshingNewAccount(){
        ModelCatalogRequests requests=new ModelCatalogRequests();
        int old=requests.begin();
        requests.keyChanged();
        requests.credentialChanged();
        assertFalse(requests.isCurrent(old));
        assertFalse(requests.finish());
        assertFalse(requests.busy());
    }
    @Test public void newKeyWhenIdleDoesNotQueueDuplicateRefresh(){
        ModelCatalogRequests requests=new ModelCatalogRequests();
        requests.keyChanged();
        int current=requests.begin();
        assertTrue(requests.isCurrent(current));
        assertFalse(requests.finish());
    }
}
