package com.evohime.android;

import java.io.IOException;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;
import org.junit.Test;
import static org.junit.Assert.*;

public class AndroidUpdateChecksTest {
    private static final String HASH="sha256:"+String.join("",java.util.Collections.nCopies(64,"a"));
    private AndroidUpdateChecks.Payload payload() throws IOException{
        return new AndroidUpdateChecks.Payload(new AndroidUpdate("0.0.203",123,HASH),"Release notes");
    }

    @Test public void foregroundReopeningReusesActualTimestampUntilAutomaticInterval() throws Exception{
        AndroidUpdateChecks checks=new AndroidUpdateChecks();
        AtomicLong elapsed=new AtomicLong(1000),wall=new AtomicLong(90000);
        AtomicInteger calls=new AtomicInteger();
        AndroidUpdateChecks.Loader loader=()->{calls.incrementAndGet();elapsed.addAndGet(100);wall.addAndGet(100);return payload();};
        AndroidUpdateChecks.Snapshot first=checks.check(false,elapsed::get,wall::get,loader);
        assertTrue(first.successful());assertEquals(90100,first.checkedAtMillis);
        assertEquals(1100+AndroidUpdateChecks.AUTOMATIC_INTERVAL_MS,first.nextAutomaticAt);
        elapsed.set(first.nextAutomaticAt-1);wall.set(100000);
        assertSame(first,checks.check(false,elapsed::get,wall::get,loader));
        assertEquals(90100,first.checkedAtMillis);assertEquals(1,calls.get());
        elapsed.set(first.nextAutomaticAt);
        AndroidUpdateChecks.Snapshot refreshed=checks.check(false,elapsed::get,wall::get,loader);
        assertNotSame(first,refreshed);assertEquals(2,calls.get());assertEquals(100100,refreshed.checkedAtMillis);
    }

    @Test public void foregroundRefreshHonorsAbsenceThrottleAndFailureBackoff() throws Exception{
        AndroidUpdateChecks checks=new AndroidUpdateChecks();AtomicLong now=new AtomicLong(1000);
        assertFalse(checks.shouldRefreshOnForeground(0,60000));
        AndroidUpdateChecks.Snapshot first=checks.check(false,now::get,()->100L,this::payload);
        assertFalse(checks.shouldRefreshOnForeground(-1,62000));
        assertFalse(checks.shouldRefreshOnForeground(62000,61000));
        assertFalse(checks.shouldRefreshOnForeground(2000,61999));
        assertTrue(checks.shouldRefreshOnForeground(2000,62000));
        assertFalse(checks.shouldRefreshOnForeground(2000,first.nextAutomaticAt));
        now.set(62000);checks.check(true,now::get,()->200L,this::payload);
        assertFalse(checks.shouldRefreshOnForeground(1000,63000));
        now.set(92000);checks.check(true,now::get,()->300L,()->{throw new IOException("fixture");});
        assertFalse(checks.shouldRefreshOnForeground(1000,100000));
        assertFalse(checks.shouldRefreshOnForeground(1000,140000));
    }

    @Test public void manualRefreshIsBoundedButDoesNotWaitFifteenMinutes() throws Exception{
        AndroidUpdateChecks checks=new AndroidUpdateChecks();AtomicLong now=new AtomicLong(0);AtomicInteger calls=new AtomicInteger();
        AndroidUpdateChecks.Loader loader=()->{calls.incrementAndGet();return payload();};
        AndroidUpdateChecks.Snapshot first=checks.check(false,now::get,()->100L,loader);
        now.set(29999);assertSame(first,checks.check(true,now::get,()->200L,loader));assertEquals(1,calls.get());
        now.set(30000);AndroidUpdateChecks.Snapshot second=checks.check(true,now::get,()->300L,loader);
        assertEquals(2,calls.get());assertEquals(300,second.checkedAtMillis);
        assertSame(second,checks.check(false,now::get,()->400L,loader));
        assertEquals(30000+AndroidUpdateChecks.AUTOMATIC_INTERVAL_MS,second.nextAutomaticAt);
    }

    @Test public void repeatedFailuresBackOffAndSuccessResetsTheDelay() throws Exception{
        AndroidUpdateChecks checks=new AndroidUpdateChecks();AtomicLong now=new AtomicLong(0);AtomicInteger calls=new AtomicInteger();
        AndroidUpdateChecks.Loader fail=()->{calls.incrementAndGet();throw new IOException("fixture");};
        AndroidUpdateChecks.Snapshot first=checks.check(false,now::get,()->100L,fail);
        assertFalse(first.successful());assertEquals(0,first.checkedAtMillis);assertEquals(60000,first.nextAutomaticAt);
        now.set(59999);assertSame(first,checks.check(false,now::get,()->100L,fail));assertEquals(1,calls.get());
        AndroidUpdateChecks.Snapshot previous=first;
        long[] delays={120000,240000,480000,900000,900000};
        for(long delay:delays){
            now.set(previous.nextAutomaticAt);previous=checks.check(false,now::get,()->100L,fail);
            assertFalse(previous.successful());assertEquals(now.get()+delay,previous.nextAutomaticAt);
        }
        now.set(previous.nextAutomaticAt);
        AndroidUpdateChecks.Snapshot recovered=checks.check(false,now::get,()->500L,this::payload);
        assertTrue(recovered.successful());assertEquals(500,recovered.checkedAtMillis);
        now.set(recovered.nextAutomaticAt);
        AndroidUpdateChecks.Snapshot afterRecovery=checks.check(false,now::get,()->600L,fail);
        assertEquals(now.get()+60000,afterRecovery.nextAutomaticAt);
    }

    @Test(timeout=10000) public void concurrentActivitiesShareOneActualCheck() throws Exception{
        AndroidUpdateChecks checks=new AndroidUpdateChecks();AtomicLong now=new AtomicLong(0);AtomicInteger calls=new AtomicInteger();
        CountDownLatch started=new CountDownLatch(1),release=new CountDownLatch(1),otherEntered=new CountDownLatch(1);
        AndroidUpdateChecks.Loader loader=()->{
            calls.incrementAndGet();started.countDown();
            if(!release.await(5,TimeUnit.SECONDS))throw new IOException("fixture timeout");
            return payload();
        };
        ExecutorService workers=Executors.newFixedThreadPool(2);
        try{
            java.util.concurrent.Future<AndroidUpdateChecks.Snapshot> first=workers.submit(()->checks.check(false,now::get,()->123L,loader));
            assertTrue(started.await(3,TimeUnit.SECONDS));
            java.util.concurrent.Future<AndroidUpdateChecks.Snapshot> second=workers.submit(()->{otherEntered.countDown();return checks.check(true,now::get,()->456L,loader);});
            assertTrue(otherEntered.await(3,TimeUnit.SECONDS));now.set(1000);release.countDown();
            AndroidUpdateChecks.Snapshot a=first.get(3,TimeUnit.SECONDS),b=second.get(3,TimeUnit.SECONDS);
            assertSame(a,b);assertTrue(a.successful());assertEquals(1,calls.get());
            assertEquals(123,a.checkedAtMillis);assertEquals(1000+AndroidUpdateChecks.AUTOMATIC_INTERVAL_MS,a.nextAutomaticAt);
        }finally{release.countDown();workers.shutdownNow();}
    }

    @Test public void successfulFallbackIsCachedAsASuccessNotAsAFailure() throws Exception{
        AndroidUpdateChecks checks=new AndroidUpdateChecks();AtomicLong now=new AtomicLong(0);AtomicInteger reads=new AtomicInteger();
        AndroidUpdateChecks.Loader loader=()->new AndroidUpdateChecks.Payload(AndroidReleaseDiscovery.discover((source,id,trace)->{
            reads.incrementAndGet();
            if(source==AndroidReleaseDiscovery.Source.RELEASE_API)throw new IOException("HTTP 403");
            return "{\"version\":\"0.0.203\",\"size\":123,\"digest\":\""+HASH+"\",\"source_commit\":\""+String.join("",java.util.Collections.nCopies(40,"b"))+"\"}";
        },(source,stage,value)->{}),"notes");
        AndroidUpdateChecks.Snapshot first=checks.check(false,now::get,()->100L,loader);
        assertTrue(first.successful());assertEquals(2,reads.get());
        now.set(1);assertSame(first,checks.check(false,now::get,()->200L,loader));assertEquals(2,reads.get());
        assertEquals(AndroidUpdateChecks.AUTOMATIC_INTERVAL_MS,first.nextAutomaticAt);
    }

    @Test public void freshProcessCacheKeepsExactAssetIdsAndExpiresAtAutomaticDeadline() throws Exception{
        AndroidUpdateChecks checks=new AndroidUpdateChecks();AtomicLong now=new AtomicLong(500);
        AndroidUpdate metadata=new AndroidUpdate("0.0.256",123,HASH,41,42);
        AndroidUpdateChecks.Snapshot checked=checks.check(false,now::get,()->900L,
            ()->new AndroidUpdateChecks.Payload(metadata,"notes"));
        assertSame(checked,checks.cachedAutomaticSnapshot(500));
        AndroidUpdateChecks.Snapshot live=checks.cachedAutomaticSnapshot(checked.nextAutomaticAt-1);
        assertSame(metadata,live.payload.metadata);assertEquals(41,live.payload.metadata.assetId);assertEquals(42,live.payload.metadata.manifestAssetId);
        assertNull(checks.cachedAutomaticSnapshot(checked.nextAutomaticAt));
    }

    @Test(timeout=10000) public void cachedAccessorDoesNotWaitForBlockedSingleFlightLoader() throws Exception{
        AndroidUpdateChecks checks=new AndroidUpdateChecks();AtomicLong now=new AtomicLong(0);
        AndroidUpdateChecks.Snapshot first=checks.check(false,now::get,()->100L,this::payload);
        now.set(first.nextAutomaticAt);
        CountDownLatch loaderStarted=new CountDownLatch(1),releaseLoader=new CountDownLatch(1);
        ExecutorService loaderThread=Executors.newSingleThreadExecutor(),readerThread=Executors.newSingleThreadExecutor();
        try{
            java.util.concurrent.Future<AndroidUpdateChecks.Snapshot> blocked=loaderThread.submit(()->checks.check(false,now::get,()->200L,()->{
                loaderStarted.countDown();
                if(!releaseLoader.await(5,TimeUnit.SECONDS))throw new IOException("fixture timeout");
                return payload();
            }));
            assertTrue(loaderStarted.await(3,TimeUnit.SECONDS));
            java.util.concurrent.Future<AndroidUpdateChecks.Snapshot> read=readerThread.submit(()->checks.cachedAutomaticSnapshot(now.get()));
            assertNull(read.get(2,TimeUnit.SECONDS));
            releaseLoader.countDown();assertTrue(blocked.get(3,TimeUnit.SECONDS).successful());
        }finally{releaseLoader.countDown();loaderThread.shutdownNow();readerThread.shutdownNow();}
    }
}
