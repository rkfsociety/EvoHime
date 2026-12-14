package com.evohime.android;

/** Makes line endings explicit in the review, without changing submitted content. */
final class GithubReviewText {
    static String line(String value){
        if(value.endsWith("\r\n"))return value.substring(0,value.length()-2).replace("\r","[CR]")+" [CRLF]";
        if(value.endsWith("\n"))return value.substring(0,value.length()-1).replace("\r","[CR]");
        return value.replace("\r","[CR]")+" [нет перевода строки]";
    }
}
