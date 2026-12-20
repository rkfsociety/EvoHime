package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class GithubPickerTest {
    @Test public void searchIsCaseInsensitiveAndTrimmed(){
        assertTrue(GithubPicker.matches("Owner/Project · Приватный"," PROJECT "));
        assertTrue(GithubPicker.matches("feature/mobile",""));
        assertFalse(GithubPicker.matches("main","dev"));
    }
    @Test public void browserLinkRejectsUnsafeTargets(){
        assertTrue(GithubPicker.validRepository("owner/project.git"));
        assertFalse(GithubPicker.validRepository("owner/.."));
        assertFalse(GithubPicker.validRepository("../project"));
        assertFalse(GithubPicker.validRepository("https://other.example"));
    }
    @Test public void neverDisplaysRawUnexpectedErrors(){
        assertEquals("Войдите в GitHub повторно",GithubPicker.error("ERR\ngithub_auth_failed","fallback"));
        assertEquals("fallback",GithubPicker.error("ERR\nunknown server payload","fallback"));
        assertTrue(GithubPicker.error("ERR\ngithub_workflow_permission:"+"a".repeat(40),"fallback").contains("workflow"));
        assertEquals("Сохранённый план недоступен или уже закрыт.",GithubPicker.error("ERR\ngithub_no_saved_plan","fallback"));
    }
    @Test public void ciPollingWaitsForRunsAndStopsAtLimit(){
        assertTrue(GithubPicker.pollCi(0,0,1));
        assertTrue(GithubPicker.pollCi(3,1,1));
        assertFalse(GithubPicker.pollCi(3,0,1));
        assertFalse(GithubPicker.pollCi(3,1,0));
    }
}
