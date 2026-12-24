package com.evohime.android;

import java.util.ArrayList;
import java.util.List;
import java.util.LinkedHashSet;
import java.util.HashSet;
import java.util.Set;

/** Dialog-local model choices; never writes the chat or settings selection. */
final class HiveScheduleModels {
    private RouterProvider provider;
    private int generation;
    private final ArrayList<String> ids=new ArrayList<>();
    private final HashSet<String> free=new HashSet<>();

    HiveScheduleModels(RouterProvider provider,String saved){change(provider,saved);}
    RouterProvider provider(){return provider;}
    void change(RouterProvider next,String saved){
        provider=next;generation++;ids.clear();free.clear();ids.add("");
        if(valid(saved))ids.add(saved);
    }
    int begin(){return ++generation;}
    boolean current(RouterProvider route,int request){return route==provider&&request==generation;}
    boolean apply(RouterProvider route,int request,List<String> catalog,Set<String> freeHints){
        if(!current(route,request))return false;
        LinkedHashSet<String> unique=new LinkedHashSet<>();
        for(String id:catalog)if(valid(id))unique.add(id);
        ids.clear();ids.add("");free.clear();free.addAll(freeHints);
        // Keep free choices first without rewriting the exact ID.
        for(String id:unique)if(provider.isFree(id,free))ids.add(id);
        for(String id:unique)if(!provider.isFree(id,free))ids.add(id);
        return true;
    }
    List<String> ids(){return new ArrayList<>(ids);}
    String modelAt(int position){return position>0&&position<ids.size()?ids.get(position):"";}
    int position(String id){return Math.max(0,ids.indexOf(id));}
    boolean free(String id){return provider.isFree(id,free);}
    void close(){generation++;}
    private static boolean valid(String id){return id!=null&&!id.trim().isEmpty()&&id.equals(id.trim())&&id.length()<=256;}
}
