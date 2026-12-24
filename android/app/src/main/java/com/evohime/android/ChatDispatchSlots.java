package com.evohime.android;

import java.util.LinkedHashSet;

/** Main-thread scheduler for independently ordered chat FIFOs. */
final class ChatDispatchSlots {
    static final int LIMIT=3;
    private final LinkedHashSet<String> waiting=new LinkedHashSet<>(),running=new LinkedHashSet<>();
    void request(String chat){if(!chat.isEmpty()&&!running.contains(chat))waiting.add(chat);}
    void cancelWaiting(String chat){waiting.remove(chat);}
    String beginNext(){
        if(running.size()>=LIMIT||waiting.isEmpty())return null;
        String chat=waiting.iterator().next();waiting.remove(chat);running.add(chat);return chat;
    }
    void complete(String chat){running.remove(chat);}
    boolean running(String chat){return running.contains(chat);}
    int count(){return running.size();}
}
