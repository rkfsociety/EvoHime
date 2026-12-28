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
    // Background activity is not a user opening a chat. Order by actual
    // observed timestamps without displacing a more recent user action.
    static List<String> mergeObserved(List<String> previous,java.util.Map<String,Long> timestamps){
        ArrayList<String> result=new ArrayList<>();
        for(String id:previous)if(id!=null&&!id.isEmpty()&&!result.contains(id))result.add(id);
        for(String id:timestamps.keySet())if(id!=null&&!id.isEmpty()&&!result.contains(id))result.add(id);
        result.sort((a,b)->Long.compare(timestamps.getOrDefault(b,0L),timestamps.getOrDefault(a,0L)));
        return new ArrayList<>(result.subList(0,Math.min(LIMIT,result.size())));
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
