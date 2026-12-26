package com.evohime.android;

import java.nio.charset.StandardCharsets;

/** A user-reviewed text draft only. It never grants access or dispatches work. */
final class PersonalProjectDraft {
    static final int MAX_BYTES=512;
    private PersonalProjectDraft(){}
    static String objective(String text){
        if(text==null)return "";
        String normalized=text.replaceAll("[\\p{Z}\\s]+"," ").trim();
        return normalized.isEmpty()||normalized.getBytes(StandardCharsets.UTF_8).length>MAX_BYTES?"":normalized;
    }
    static boolean sameTarget(ChatCatalog.Item expected,ChatCatalog.Item current){
        return expected!=null&&current!=null&&expected.id.equals(current.id)&&expected.name.equals(current.name)&&
            expected.repository.equals(current.repository)&&expected.branch.equals(current.branch)&&
            expected.githubAccountId==current.githubAccountId&&!expected.archived&&!current.archived;
    }
}
