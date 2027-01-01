package com.evohime.android;

import java.io.File;
import java.io.IOException;
import org.junit.Test;
import static org.junit.Assert.*;

public final class AndroidUpdateDownloadTest {
    private static final String HASH="sha256:"+String.join("",java.util.Collections.nCopies(64,"a"));
    private AndroidUpdate candidate(long asset,long manifest) throws IOException{
        return new AndroidUpdate("0.0.256",1234,HASH,asset,manifest);
    }

    @Test public void activityObserversShareOneDownloadAndOneVerifiedResult() throws Exception{
        AndroidUpdateDownload process=new AndroidUpdateDownload();
        AndroidUpdate release=candidate(27,28);
        assertTrue(process.begin(release));
        assertFalse(process.begin(candidate(27,28)));
        process.progress(release,42);
        AndroidUpdateDownload.Snapshot recreatedActivity=process.snapshot();
        assertEquals(AndroidUpdateDownload.Stage.DOWNLOADING,recreatedActivity.stage);
        assertSame(release,recreatedActivity.candidate);
        assertEquals(42,recreatedActivity.percent);
        File verified=new File("android-update-0.0.256.apk");
        assertTrue(process.complete(release,verified));
        assertFalse(process.begin(candidate(27,28)));
        AndroidUpdateDownload.Snapshot handoff=process.takeReady();
        assertSame(release,handoff.candidate);assertSame(verified,handoff.file);
        assertEquals(AndroidUpdateDownload.Stage.IDLE,process.snapshot().stage);
        assertNull(process.takeReady());
    }

    @Test public void failureReleasesSingleFlightForAnExplicitRetry() throws Exception{
        AndroidUpdateDownload process=new AndroidUpdateDownload();AndroidUpdate release=candidate(27,28);
        assertTrue(process.begin(release));process.fail(release);
        assertEquals(AndroidUpdateDownload.Stage.FAILED,process.snapshot().stage);
        AndroidUpdateDownload.Snapshot failed=process.takeFailed();
        assertSame(release,failed.candidate);assertEquals(AndroidUpdateDownload.Stage.IDLE,process.snapshot().stage);
        assertNull(process.takeFailed());
        AndroidUpdate retry=candidate(27,29);
        assertTrue(process.begin(retry));
        process.fail(release);
        assertEquals(AndroidUpdateDownload.Stage.DOWNLOADING,process.snapshot().stage);
        assertSame(retry,process.snapshot().candidate);
    }

    @Test public void failedCandidateCannotRestoreAfterNewerCheckOrNoUpdate() throws Exception{
        AndroidUpdate failed=candidate(27,28);
        assertTrue(AndroidUpdateDownload.isCurrentNewerCandidate(failed,candidate(27,28),"0.0.255"));
        assertFalse(AndroidUpdateDownload.isCurrentNewerCandidate(failed,candidate(29,30),"0.0.255"));
        assertFalse(AndroidUpdateDownload.isCurrentNewerCandidate(failed,null,"0.0.255"));
        assertFalse(AndroidUpdateDownload.isCurrentNewerCandidate(failed,candidate(27,28),"0.0.256"));
    }
}
