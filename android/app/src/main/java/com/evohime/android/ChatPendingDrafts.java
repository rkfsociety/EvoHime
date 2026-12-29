package com.evohime.android;

import java.util.ArrayList;
import java.util.List;
import java.util.Set;

/** Unaccepted outgoing prompts only. The Core journal owns accepted turns. */
final class ChatPendingDrafts {
    static final int LIMIT=20;
    private static final Object LOCK=new Object();
    static final class Entry {
        final String turn,prompt,imageDigest,imageProvider,imageModel,provider;
        Entry(String turn,String prompt){this(turn,prompt,"","","","");}
        Entry(String turn,String prompt,String imageDigest,String imageProvider,String imageModel){this(turn,prompt,imageDigest,imageProvider,imageModel,imageProvider);}
        Entry(String turn,String prompt,String imageDigest,String imageProvider,String imageModel,String provider){
            this.turn=turn;this.prompt=prompt;this.imageDigest=imageDigest;this.imageProvider=imageProvider;this.imageModel=imageModel;this.provider=provider;
        }
        // Old text-only pending entries never stored a provider. Unknown
        // ownership must not authorize active-key mutation for any vendor.
        boolean blocksProvider(RouterProvider route){
            String effective=provider.isEmpty()?imageProvider:provider;
            if(effective.isEmpty())return true;
            for(RouterProvider known:RouterProvider.values())if(known.id.equals(effective))return known==route;
            return true;
        }
    }
    interface Store {
        List<Entry> read(String chat)throws Exception;
        String draft(String chat);
        // A non-null draft must be updated atomically with the pending list.
        boolean write(String chat,List<Entry> entries,String draft)throws Exception;
    }
    private final Store store;
    ChatPendingDrafts(Store store){this.store=store;}
    List<String> ids(String chat)throws Exception{
        synchronized(LOCK){
            List<String> ids=new ArrayList<>();
            for(Entry entry:store.read(chat))ids.add(entry.turn);
            return ids;
        }
    }
    boolean enqueue(String chat,String turn,String prompt)throws Exception{return enqueue(chat,turn,prompt,"","","");}
    boolean enqueue(String chat,String turn,String prompt,String imageDigest,String imageProvider,String imageModel)throws Exception{
        return enqueue(chat,turn,prompt,imageDigest,imageProvider,imageModel,imageProvider);
    }
    boolean enqueue(String chat,String turn,String prompt,String imageDigest,String imageProvider,String imageModel,String provider)throws Exception{
        synchronized(LOCK){
            if(!validImageReference(imageDigest,imageProvider,imageModel)||!validProviderReference(provider,imageProvider))return false;
            List<Entry> entries=new ArrayList<>(store.read(chat));
            if(entries.size()>=LIMIT||chat.isEmpty()||turn.isEmpty()||prompt.trim().isEmpty())return false;
            for(Entry entry:entries)if(entry.turn.equals(turn))return false;
            entries.add(new Entry(turn,prompt,imageDigest,imageProvider,imageModel,provider));
            return store.write(chat,entries,"");
        }
    }
    static boolean validProviderReference(String provider,String imageProvider){
        if(provider==null||imageProvider==null)return false;
        if(!provider.isEmpty()){
            boolean known=false;
            for(RouterProvider route:RouterProvider.values())if(route.id.equals(provider))known=true;
            if(!known)return false;
        }
        return imageProvider.isEmpty()||provider.isEmpty()||imageProvider.equals(provider);
    }
    static boolean validImageReference(String digest,String provider,String model){
        if(digest==null||provider==null||model==null)return false;
        if(digest.isEmpty())return provider.isEmpty()&&model.isEmpty();
        return digest.matches("[0-9a-f]{64}")&&!provider.isEmpty()&&provider.length()<=80&&!model.isEmpty()&&model.length()<=256;
    }
    boolean remove(String chat,String turn)throws Exception{
        synchronized(LOCK){
            List<Entry> entries=new ArrayList<>(store.read(chat));
            if(!entries.removeIf(e->e.turn.equals(turn)))return true;
            return store.write(chat,entries,null);
        }
    }
    List<Entry> reconcile(String chat,Set<String> accepted)throws Exception{
        synchronized(LOCK){
            List<Entry> entries=new ArrayList<>(store.read(chat));
            if(entries.removeIf(e->accepted.contains(e.turn))&&!store.write(chat,entries,null))
                throw new IllegalStateException("Pending draft reconciliation failed");
            return entries;
        }
    }
    boolean moveToDraft(String chat,String turn)throws Exception{
        synchronized(LOCK){
            if(!store.draft(chat).isEmpty())return false;
            List<Entry> entries=new ArrayList<>(store.read(chat));
            for(int i=0;i<entries.size();i++){
                Entry entry=entries.get(i);
                if(entry.turn.equals(turn)){
                    if(!entry.imageDigest.isEmpty())return false; // Image drafts must not silently become text-only.
                    entries.remove(i);
                    return store.write(chat,entries,entry.prompt);
                }
            }
            return false;
        }
    }
    boolean clear(String chat)throws Exception{
        synchronized(LOCK){return store.write(chat,new ArrayList<>(),"");}
    }
}
