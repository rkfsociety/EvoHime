package com.evohime.android;

import java.util.HashMap;
import java.util.function.BiConsumer;
import java.util.function.Function;

/** Drafts isolated by immutable conversation ID, with an injectable local store. */
final class ChatDrafts {
    private final Function<String,String> read;
    private final BiConsumer<String,String> write;
    ChatDrafts(){
        HashMap<String,String> drafts=new HashMap<>();
        read=id->drafts.getOrDefault(id,"");
        write=(id,value)->{if(value.isEmpty())drafts.remove(id);else drafts.put(id,value);};
    }
    ChatDrafts(Function<String,String> read,BiConsumer<String,String> write){
        this.read=read;this.write=write;
    }
    String get(String id){return id.isEmpty()?"":read.apply(id);}
    boolean hasDraft(String id){return !get(id).trim().isEmpty();}
    void put(String id,String value){
        if(!id.isEmpty()&&!get(id).equals(value))write.accept(id,value);
    }
}
