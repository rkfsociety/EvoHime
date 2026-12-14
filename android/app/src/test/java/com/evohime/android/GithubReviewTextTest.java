package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class GithubReviewTextTest {
    @Test public void showsLineEndingDifferences(){
        assertEquals("a",GithubReviewText.line("a\n"));
        assertEquals("a [CRLF]",GithubReviewText.line("a\r\n"));
        assertEquals("a [нет перевода строки]",GithubReviewText.line("a"));
        assertEquals("a[CR]b",GithubReviewText.line("a\rb\n"));
    }
}
