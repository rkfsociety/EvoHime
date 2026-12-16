package com.evohime.android;

import android.content.pm.PackageInstaller;
import org.junit.Test;
import static org.junit.Assert.*;

public final class UpdateInstallStateTest {
    @Test public void onlyCurrentSessionCanReport(){
        assertTrue(UpdateInstallState.matches(17,17,17));
        assertFalse(UpdateInstallState.matches(-1,-1,-1));
        assertFalse(UpdateInstallState.matches(17,16,16));
        assertFalse(UpdateInstallState.matches(17,17,16));
    }
    @Test public void pendingIsNotTerminal(){
        assertFalse(UpdateInstallState.isTerminal(Integer.MIN_VALUE));
        assertFalse(UpdateInstallState.isTerminal(PackageInstaller.STATUS_PENDING_USER_ACTION));
        assertTrue(UpdateInstallState.isTerminal(PackageInstaller.STATUS_SUCCESS));
        assertTrue(UpdateInstallState.isTerminal(PackageInstaller.STATUS_FAILURE_ABORTED));
    }
    @Test public void failureIsNotDisplayedAsSuccess(){
        assertTrue(UpdateInstallState.resultMessage(PackageInstaller.STATUS_FAILURE_ABORTED).contains("отменена"));
        assertTrue(UpdateInstallState.resultMessage(PackageInstaller.STATUS_FAILURE_STORAGE).contains("места"));
        assertTrue(UpdateInstallState.resultMessage(PackageInstaller.STATUS_FAILURE).startsWith("Не удалось"));
        assertTrue(UpdateInstallState.resultMessage(PackageInstaller.STATUS_SUCCESS).startsWith("Установка завершена"));
    }
}
