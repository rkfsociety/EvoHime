package com.evohime.android;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

/** Presentation-only search and bounded recent-chat ordering. */
final class HomeChatIndex {
    private static final int LIMIT=10;
    private HomeChatIndex(){}
    static boolean matches(String query,String... fields){
        String needle=query.trim().toLowerCase(Locale.ROOT);
        if(needle.isEmpty())return true;
        for(String field:fields)if(field!=null&&field.toLowerCase(Locale.ROOT).contains(needle))return true;
        return false;
    }
    static List<String> touch(List<String> previous,String id){
        ArrayList<String> result=new ArrayList<>();
        if(id!=null&&!id.isEmpty())result.add(id);
        for(String old:previous){
            if(result.size()>=LIMIT)break;
            if(old!=null&&!old.isEmpty()&&!result.contains(old))result.add(old);
        }
        return result;
    }
}
