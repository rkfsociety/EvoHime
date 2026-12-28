package com.evohime.android;

import android.content.SharedPreferences;
import org.json.*;
import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

/** UI labels, archive flags and selected IDs; conversation content remains in Rust storage. */
final class ChatCatalog {
    // Reserved local identity, compatible with the native UUID-based history key.
    static final String PERSONAL_CHAT_ID="android-chat-a7740a0c-5810-4b13-8050-6f63726d17ec";
    static final String PERSONAL_CHAT_TITLE="Личный чат Евы";
    static boolean isPersonalChat(String id){return PERSONAL_CHAT_ID.equals(id);}
    static final class Item {
        final String id,name,project,repository,branch;
        final long githubAccountId;
        final boolean archived, scheduled;
        Item(String id,String name,String project){this(id,name,project,false);}
        Item(String id,String name,String project,boolean archived){
            this(id,name,project,archived,"","",0);
        }
        Item(String id,String name,String project,boolean archived,String repository,String branch,long githubAccountId){
            this(id,name,project,archived,repository,branch,githubAccountId,false);
        }
        Item(String id,String name,String project,boolean archived,String repository,String branch,long githubAccountId,boolean scheduled){
            this.id=id;this.name=name;this.project=project;this.archived=archived;this.repository=repository;this.branch=branch;this.githubAccountId=githubAccountId;this.scheduled=scheduled;
        }
        Item withName(String name){return new Item(id,name,project,archived,repository,branch,githubAccountId,scheduled);}
        Item withArchived(boolean value){return new Item(id,name,project,value,repository,branch,githubAccountId,scheduled);}
    }
    private final SharedPreferences prefs;
    private final ArrayList<Item> projects=new ArrayList<>(),chats=new ArrayList<>();
    private String projectId="local",chatId="";
    ChatCatalog(SharedPreferences prefs){
        this.prefs=prefs;
        projects.add(new Item("local","Личные",""));
        try{
            JSONArray data=new JSONArray(prefs.getString("chat_projects","[]"));
            for(int i=0;i<data.length();i++){
                JSONObject item=data.getJSONObject(i);String id=item.getString("id");
                Item loaded=new Item(id,item.getString("name"),"",false,item.optString("repository",""),item.optString("branch",""),item.optLong("github_account_id",0));
                if(find(projects,id)==null)projects.add(loaded);
                else if(id.equals("local"))projects.set(0,loaded);
            }
            // An explicitly empty saved catalog is intentional: never recreate deleted chats.
            if(!prefs.contains("chat_catalog"))chats.add(new Item("android-eva-chat","Основной чат","local"));
            else{
                data=new JSONArray(prefs.getString("chat_catalog","[]"));
                for(int i=0;i<data.length();i++){
                    JSONObject item=data.getJSONObject(i);String id=item.getString("id"),project=item.getString("project");
                    if(isPersonalChat(id)){if(find(chats,id)==null)chats.add(personalItem());}
                    else if(find(chats,id)==null&&find(projects,project)!=null)
                        chats.add(new Item(id,item.getString("name"),project,item.optBoolean("archived",false),"","",0,item.optBoolean("scheduled",false)));
                }
            }
        }catch(JSONException ignored){}
        String savedProject=prefs.getString("active_project","local"),savedChat=prefs.getString("active_chat","android-eva-chat");
        if(find(projects,savedProject)!=null)projectId=savedProject;
        chatId=isPersonalChat(savedChat)&&find(chats,PERSONAL_CHAT_ID)!=null?PERSONAL_CHAT_ID:chooseActiveId(chats,projectId,savedChat);
    }
    private static Item personalItem(){return new Item(PERSONAL_CHAT_ID,PERSONAL_CHAT_TITLE,"");}
    private static Item find(List<Item> items,String id){for(Item item:items)if(item.id.equals(id))return item;return null;}
    static ArrayList<Item> filtered(List<Item> items,String project,boolean archived){
        ArrayList<Item> result=new ArrayList<>();
        for(Item item:items)if(!isPersonalChat(item.id)&&item.project.equals(project)&&item.archived==archived)result.add(item);
        return result;
    }
    static String chooseActiveId(List<Item> items,String project,String preferred){
        ArrayList<Item> active=filtered(items,project,false);
        if(find(active,preferred)!=null)return preferred;
        return active.isEmpty()?"":active.get(0).id;
    }
    ArrayList<Item> projects(){return new ArrayList<>(projects);}
    boolean hasChat(String id){return id!=null&&!id.isEmpty()&&find(chats,id)!=null;}
    static String projectForChat(List<Item> items,String chatId){
        Item item=find(items,chatId);return item==null||isPersonalChat(chatId)?"":item.project;
    }
    String projectForChat(String chatId){return projectForChat(chats,chatId);}
    boolean scheduledChat(String id){Item item=find(chats,id);return item!=null&&item.scheduled;}
    boolean archivedChat(String id){Item item=find(chats,id);return item!=null&&item.archived;}
    // Only the durable schedule projection can supply this exact identity.
    // Never rename, unarchive, move or convert an existing ordinary chat.
    private boolean addScheduledChat(String id,String project,String name){
        if(!HiveTaskHistory.validScheduledChatId(id)||isPersonalChat(id)||AssistantPrompt.CHAT_ID.equals(id)
                ||find(projects,project)==null||find(chats,id)!=null)return false;
        String title=ChatTitle.clean(name);
        if(title.isEmpty())return false;
        chats.add(new Item(id,title,project,false,"","",0,true));return true;
    }
    boolean mergeScheduledChats(List<HiveTaskHistory.ScheduledChat> descriptors){
        boolean changed=false;
        for(HiveTaskHistory.ScheduledChat chat:descriptors)changed|=addScheduledChat(chat.id,chat.project,chat.title);
        if(changed)persist();
        return changed;
    }
    String hiveProjectsJson(){
        JSONArray data=new JSONArray();
        for(Item item:projects){try{data.put(new JSONObject().put("id",item.id).put("name",item.name));}
            catch(JSONException e){throw new IllegalStateException(e);}}
        return data.toString();
    }
    ArrayList<Item> chats(){return chats(projectId);}
    ArrayList<Item> chats(String project){return filtered(chats,project,false);}
    ArrayList<Item> archivedChats(String project){return filtered(chats,project,true);}
    String projectName(){return find(projects,projectId).name;}
    String chatName(){Item item=find(chats,chatId);return ChatTitle.display(item==null?"":item.name);}
    boolean needsTitle(String id){Item item=find(chats,id);return !isPersonalChat(id)&&item!=null&&item.name.isEmpty();}
    boolean applyGeneratedTitle(String id,String generated){
        if(!needsTitle(id))return false;
        String title=ChatTitle.clean(generated);if(title.isEmpty())return false;
        if(!replaceName(chats,id,title))return false;persist();return true;
    }
    String chatId(){return chatId;}
    void selectProject(String id){if(find(projects,id)==null)return;projectId=id;chatId=chooseActiveId(chats,id,chatId);persist();}
    void selectChat(String id){if(isPersonalChat(id)){openPersonalChat();return;}Item item=find(chats,id);if(item!=null&&!item.archived&&item.project.equals(projectId)){chatId=id;persist();}}
    Item activeProject(){return find(projects,projectId);}
    /** A personal turn has no repository, Hive city or project access grant. */
    Item activeChatProject(){return isPersonalChat(chatId)?new Item("",PERSONAL_CHAT_TITLE,""):activeProject();}
    boolean hasPersonalChat(){return find(chats,PERSONAL_CHAT_ID)!=null;}
    /** On demand only, without selecting or changing a real project or sending a request. */
    void openPersonalChat(){
        if(!hasPersonalChat())chats.add(personalItem());
        chatId=PERSONAL_CHAT_ID;persist();
    }
    Item project(String id){return find(projects,id);}
    static String newProjectName(String name,String repository){
        String explicit=name==null?"":name.trim();
        if(!explicit.isEmpty())return explicit;
        return GithubPicker.validRepository(repository)?repository.substring(repository.lastIndexOf('/')+1):"";
    }
    void addProject(String name){addProject(name,"","",0);}
    void addProject(String name,String repository,String branch,long accountId){
        String resolved=newProjectName(name,repository);if(resolved.isEmpty())return;
        String id=UUID.randomUUID().toString();projects.add(new Item(id,resolved,"",false,repository,branch,accountId));projectId=id;addChat(id);
    }
    void bindProject(String id,String repository,String branch,long accountId){
        for(int i=0;i<projects.size();i++){Item p=projects.get(i);if(p.id.equals(id)){
            projects.set(i,new Item(p.id,p.name,"",false,repository,branch,accountId));persist();return;
        }}
    }
    /** Materialize the dedicated voice conversation only when its history is opened. */
    void openAssistantChat(){
        projectId="local";
        Item existing=find(chats,AssistantPrompt.CHAT_ID);
        if(existing==null)chats.add(new Item(AssistantPrompt.CHAT_ID,"Голосовой помощник","local"));
        else if(existing.archived){
            chats.set(chats.indexOf(existing),existing.withArchived(false));
        }
        chatId=AssistantPrompt.CHAT_ID;
        persist();
    }
    void addChat(String project){if(find(projects,project)==null)return;projectId=project;chatId="android-chat-"+UUID.randomUUID();chats.add(new Item(chatId,"",projectId));persist();}
    void setArchived(String id,boolean value){
        if(isPersonalChat(id))return;
        for(int i=0;i<chats.size();i++){
            Item item=chats.get(i);
            if(item.id.equals(id)){chats.set(i,item.withArchived(value));if(!isPersonalChat(chatId))chatId=chooseActiveId(chats,projectId,chatId);persist();return;}
        }
    }
    void removeChat(String id){
        if(isPersonalChat(id)||scheduledChat(id))return;
        if(chats.removeIf(item->item.id.equals(id))){if(!isPersonalChat(chatId))chatId=chooseActiveId(chats,projectId,chatId);persist();}
    }
    private boolean replaceName(ArrayList<Item> items,String id,String name){
        String trimmed=name.trim();if(trimmed.isEmpty()||trimmed.length()>80)return false;
        for(int i=0;i<items.size();i++){Item item=items.get(i);if(item.id.equals(id)){items.set(i,item.withName(trimmed));return true;}}
        return false;
    }
    void renameProject(String id,String name){if(replaceName(projects,id,name))persist();}
    void renameChat(String id,String name){if(!isPersonalChat(id)&&replaceName(chats,id,name))persist();}
    private JSONArray encode(ArrayList<Item> items){
        JSONArray data=new JSONArray();
        for(Item item:items){try{data.put(new JSONObject().put("id",item.id).put("name",item.name).put("project",item.project).put("archived",item.archived).put("scheduled",item.scheduled).put("repository",item.repository).put("branch",item.branch).put("github_account_id",item.githubAccountId));}catch(JSONException e){throw new IllegalStateException(e);}}
        return data;
    }
    private void persist(){prefs.edit().putString("chat_projects",encode(projects).toString()).putString("chat_catalog",encode(chats).toString()).putString("active_project",projectId).putString("active_chat",chatId).apply();}
}
