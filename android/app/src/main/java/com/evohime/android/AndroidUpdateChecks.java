package com.evohime.android;

import java.util.Objects;
import java.util.function.LongSupplier;

/**
 * Process-wide release metadata coordination. Only background workers call
 * check(); concurrent callers share the completed attempt and its timestamp.
 * This cache is not used to verify or install an APK.
 */
final class AndroidUpdateChecks {
    static final long AUTOMATIC_INTERVAL_MS=15*60*1000L;
    static final long MANUAL_INTERVAL_MS=30*1000L;
    private static final long RETRY_BASE_MS=60*1000L;
    private static final long FOREGROUND_REFRESH_AFTER_MS=60*1000L;
    private static final int MAX_FAILURES=5;

    interface Loader { Payload load() throws Exception; }

    static final class Payload {
        final AndroidUpdate metadata;
        final String notes;
        Payload(AndroidUpdate metadata,String notes){
            this.metadata=Objects.requireNonNull(metadata);this.notes=Objects.requireNonNull(notes);
        }
    }

    static final class Snapshot {
        final Payload payload;
        final long checkedAtMillis,completedElapsed,nextAutomaticAt,nextManualAt;
        private Snapshot(Payload payload,long checkedAtMillis,long completedElapsed,long nextAutomaticAt,long nextManualAt){
            this.payload=payload;this.checkedAtMillis=checkedAtMillis;this.completedElapsed=completedElapsed;
            this.nextAutomaticAt=nextAutomaticAt;this.nextManualAt=nextManualAt;
        }
        boolean successful(){return payload!=null;}
    }

    private volatile Snapshot last;
    private int failures;

    /** Returns only a still-fresh successful snapshot, preserving its full asset metadata. */
    Snapshot cachedAutomaticSnapshot(long elapsedNow){
        Snapshot snapshot=last;
        if(snapshot==null||!snapshot.successful()||elapsedNow<snapshot.completedElapsed||elapsedNow>=snapshot.nextAutomaticAt)return null;
        return snapshot;
    }

    /** Returning after a meaningful absence can refresh a successful cached check.
     * Failed checks keep their automatic backoff; quick activity transitions do not fetch.
     */
    boolean shouldRefreshOnForeground(long pausedAt,long elapsedNow){
        Snapshot snapshot=last;
        return pausedAt>=0&&elapsedNow>=pausedAt&&elapsedNow-pausedAt>=FOREGROUND_REFRESH_AFTER_MS
            &&snapshot!=null&&snapshot.successful()&&elapsedNow>=snapshot.nextManualAt
            &&elapsedNow<snapshot.nextAutomaticAt;
    }

    // Holding this lock during the bounded network operation is deliberate:
    // neither the main thread nor installation/provenance checks use it.
    synchronized Snapshot check(boolean manual,LongSupplier elapsed,LongSupplier wall,Loader loader){
        long now=elapsed.getAsLong();
        if(last!=null){
            if(now<last.completedElapsed){last=null;failures=0;}
            else if(now<(manual?last.nextManualAt:last.nextAutomaticAt))return last;
        }
        Payload payload=null;
        try{payload=Objects.requireNonNull(loader.load());}
        catch(Exception unavailable){/* The actual loader records safe diagnostics once. */}
        long completed=elapsed.getAsLong();
        long automaticDelay;
        if(payload!=null){
            failures=0;automaticDelay=AUTOMATIC_INTERVAL_MS;
        }else{
            failures=Math.min(MAX_FAILURES,failures+1);
            automaticDelay=Math.min(AUTOMATIC_INTERVAL_MS,RETRY_BASE_MS*(1L<<(failures-1)));
        }
        last=new Snapshot(payload,payload==null?0:wall.getAsLong(),completed,
            completed+automaticDelay,completed+MANUAL_INTERVAL_MS);
        return last;
    }
}
