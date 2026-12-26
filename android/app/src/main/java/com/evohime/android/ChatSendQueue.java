package com.evohime.android;

import java.util.ArrayDeque;
import java.util.UUID;

/** Main-thread-owned FIFO. Failed head stays until explicit retry or cancellation. */
final class ChatSendQueue {
    static final int LIMIT=20;
    static final class Item {
        final String chatId,model,prompt,turnId,imageDigest;
        final RouterProvider provider;
        final ChatEffort effort;
        final boolean useMemory,useTools,useNetwork;
        final String githubSession,githubRepository,githubBranch;
        final long githubAccountId,accessGrant;
        boolean persisted;
        Item(String chatId,RouterProvider provider,String model,String prompt,ChatEffort effort){
            this(chatId,provider,model,prompt,effort,false);
        }
        Item(String chatId,RouterProvider provider,String model,String prompt,ChatEffort effort,boolean useMemory){
            this(chatId,provider,model,prompt,effort,useMemory,false);
        }
        Item(String chatId,RouterProvider provider,String model,String prompt,ChatEffort effort,boolean useMemory,boolean useTools){
            this(chatId,provider,model,prompt,effort,useMemory,useTools,false);
        }
        Item(String chatId,RouterProvider provider,String model,String prompt,ChatEffort effort,boolean useMemory,boolean useTools,boolean useNetwork){
            this(chatId,provider,model,prompt,effort,useMemory,useTools,useNetwork,"");
        }
        Item(String chatId,RouterProvider provider,String model,String prompt,ChatEffort effort,boolean useMemory,boolean useTools,boolean useNetwork,String githubSession){
            this(chatId,provider,model,prompt,effort,useMemory,useTools,useNetwork,githubSession,"","",0);
        }
        Item(String chatId,RouterProvider provider,String model,String prompt,ChatEffort effort,boolean useMemory,boolean useTools,boolean useNetwork,String githubSession,String repository,String branch,long accountId){
            this(chatId,provider,model,prompt,effort,useMemory,useTools,useNetwork,githubSession,repository,branch,accountId,0);
        }
        Item(String chatId,RouterProvider provider,String model,String prompt,ChatEffort effort,boolean useMemory,boolean useTools,boolean useNetwork,String githubSession,String repository,String branch,long accountId,long accessGrant){
            this(chatId,provider,model,prompt,effort,useMemory,useTools,useNetwork,githubSession,repository,branch,accountId,accessGrant,UUID.randomUUID().toString());
        }
        static Item recovery(String chat,String turn,String session,String repo,String branch,long accountId){
            return new Item(chat,RouterProvider.LITEROUTER,"","",ChatEffort.AUTO,false,false,false,session,repo,branch,accountId,0,turn);
        }
        // Reconciled, unaccepted prompts keep their original ID but no automatic grant.
        static Item restoredPending(String chat,String turn,RouterProvider provider,String model,String prompt,ChatEffort effort,
                boolean useMemory,boolean useTools,boolean useNetwork,String session,String repo,String branch,long accountId){
            return new Item(chat,provider,model,prompt,effort,useMemory,useTools,useNetwork,session,repo,branch,accountId,0,turn);
        }
        // Retrying an accepted prompt preserves its identity and never inherits an automatic write grant.
        static Item retryAccepted(String chat,String turn,RouterProvider provider,String model,String prompt,ChatEffort effort,
                boolean useMemory,boolean useTools,boolean useNetwork,String session,String repo,String branch,long accountId){
            Item item=new Item(chat,provider,model,prompt,effort,useMemory,useTools,useNetwork,session,repo,branch,accountId,0,turn);
            item.persisted=true;return item;
        }
        static Item image(String chat,RouterProvider provider,String model,String prompt,ChatEffort effort,String digest){
            return restoredImage(chat,UUID.randomUUID().toString(),provider,model,prompt,effort,digest);
        }
        static Item restoredImage(String chat,String turn,RouterProvider provider,String model,String prompt,ChatEffort effort,String digest){
            if(provider==null||!ChatPendingDrafts.validImageReference(digest,provider.id,model)||digest.isEmpty())throw new IllegalArgumentException("Invalid image binding");
            return new Item(chat,provider,model,prompt,effort,false,false,false,"","","",0,0,turn,digest);
        }
        private Item(String chatId,RouterProvider provider,String model,String prompt,ChatEffort effort,boolean useMemory,boolean useTools,boolean useNetwork,String githubSession,String repository,String branch,long accountId,long accessGrant,String turnId){
            this(chatId,provider,model,prompt,effort,useMemory,useTools,useNetwork,githubSession,repository,branch,accountId,accessGrant,turnId,"");
        }
        private Item(String chatId,RouterProvider provider,String model,String prompt,ChatEffort effort,boolean useMemory,boolean useTools,boolean useNetwork,String githubSession,String repository,String branch,long accountId,long accessGrant,String turnId,String imageDigest){
            this.turnId=turnId;this.imageDigest=imageDigest;
            this.accessGrant=accessGrant;this.chatId=chatId;this.provider=provider;this.model=model;this.prompt=prompt;this.effort=effort;this.useMemory=useMemory;this.useTools=useTools;this.useNetwork=useNetwork;this.githubSession=githubSession;this.githubRepository=repository;this.githubBranch=branch;this.githubAccountId=accountId;
        }
    }
    private final ArrayDeque<Item> items=new ArrayDeque<>();
    private Item running;
    private boolean paused;
    boolean canOffer(Item item){
        if(item==null||isFull()||item.turnId.isEmpty()
                ||(!items.isEmpty()&&!items.peekFirst().chatId.equals(item.chatId)))return false;
        for(Item queued:items)if(queued.turnId.equals(item.turnId))return false;
        return true;
    }
    boolean offer(Item item){
        if(!canOffer(item))return false;
        items.addLast(item);return true;
    }
    boolean offerRecovered(java.util.List<Item> recovered){
        if(recovered.isEmpty()||recovered.size()>LIMIT-items.size())return false;
        String chat=items.isEmpty()?recovered.get(0).chatId:items.peekFirst().chatId;
        java.util.HashSet<String> ids=new java.util.HashSet<>();
        for(Item item:items)ids.add(item.turnId);
        for(Item item:recovered){
            if(!chat.equals(item.chatId)||item.persisted||item.accessGrant!=0||item.turnId.isEmpty()
                    ||item.prompt.trim().isEmpty()||"/continue".equals(item.prompt)||!ids.add(item.turnId))return false;
        }
        items.addAll(recovered);return true;
    }
    boolean isFull(){return items.size()>=LIMIT;}
    boolean isEmpty(){return items.isEmpty();}
    boolean containsChat(String chatId){
        for(Item item:items)if(item.chatId.equals(chatId))return true;
        return false;
    }
    boolean containsProvider(RouterProvider provider){
        for(Item item:items)if(item.provider==provider)return true;
        return false;
    }
    boolean canManageChat(String id,String selected,boolean selectedBusy,boolean deleting,
            boolean voiceBusy,Item active,Item review){
        return !deleting&&!voiceBusy&&!containsChat(id)
            &&(active==null||!id.equals(active.chatId))
            &&(review==null||!id.equals(review.chatId))
            &&(!id.equals(selected)||!selectedBusy);
    }

    int size(){return items.size();}
    boolean isPaused(){return paused;}
    int waitingCount(){return items.size()-(running==null?0:1);}
    boolean canCancelWaiting(Item item){
        return item!=null&&items.contains(item)&&item!=running&&!item.persisted
            &&!(paused&&items.peekFirst()==item)&&!"/continue".equals(item.prompt);
    }
    boolean cancelWaiting(Item item){return canCancelWaiting(item)&&items.remove(item);}
    // Persist first: a storage failure must leave the live FIFO unchanged.
    boolean editWaiting(Item item,ChatPendingDrafts drafts)throws Exception{
        return canCancelWaiting(item)&&drafts.moveToDraft(item.chatId,item.turnId)&&cancelWaiting(item);
    }
    boolean discardWaiting(Item item,ChatPendingDrafts drafts)throws Exception{
        return canCancelWaiting(item)&&drafts.remove(item.chatId,item.turnId)&&cancelWaiting(item);
    }
    boolean canBegin(){return !paused&&running==null&&!items.isEmpty();}
    Item begin(){
        if(!canBegin())return null;
        running=items.peekFirst();return running;
    }
    static boolean showStop(Item active,String chat,CharSequence draft){
        return active!=null&&active.chatId.equals(chat)&&draft.toString().trim().isEmpty();
    }
    void complete(Item item){requireRunning(item);items.removeFirst();running=null;}
    void fail(Item item){requireRunning(item);running=null;paused=true;}
    void resume(){paused=false;}
    java.util.List<Item> clearPaused(){
        if(!paused)return java.util.Collections.emptyList();
        java.util.List<Item> cancelled=new java.util.ArrayList<>(items);
        items.clear();paused=false;return cancelled;
    }
    static String recoverUnstored(java.util.List<Item> cancelled,String draft){
        StringBuilder text=new StringBuilder();
        for(Item item:cancelled){
            if(item.persisted)continue;
            if(text.length()>0)text.append("\n\n");
            text.append(item.prompt);
        }
        if(!draft.isEmpty()){
            if(text.length()>0)text.append("\n\n");
            text.append(draft);
        }
        return text.toString();
    }
    private void requireRunning(Item item){
        if(item==null||running!=item||items.peekFirst()!=item)throw new IllegalStateException("Unexpected queue completion");
    }
}
