package com.evohime.android;

import org.junit.Test;
import android.content.SharedPreferences;
import java.lang.reflect.Proxy;
import java.util.HashMap;
import java.util.Map;
import java.util.Arrays;
import java.util.Collections;
import static org.junit.Assert.*;

public class ChatCatalogStateTest {
    private static SharedPreferences memoryPrefs(Map<String,String> values){
        return (SharedPreferences)Proxy.newProxyInstance(SharedPreferences.class.getClassLoader(),
            new Class<?>[]{SharedPreferences.class},(proxy,method,args)->{
                switch(method.getName()){
                    case "getString":return values.getOrDefault((String)args[0],(String)args[1]);
                    case "contains":return values.containsKey((String)args[0]);
                    case "edit":return Proxy.newProxyInstance(SharedPreferences.Editor.class.getClassLoader(),
                        new Class<?>[]{SharedPreferences.Editor.class},(editor,operation,arguments)->{
                            switch(operation.getName()){
                                case "putString":values.put((String)arguments[0],(String)arguments[1]);return editor;
                                case "apply":return null;
                                default:throw new AssertionError(operation.getName());
                            }
                        });
                    default:throw new AssertionError(method.getName());
                }
            });
    }
    @Test public void personalChatIsPermanentIndependentAndRestorable() throws Exception {
        Map<String,String> values=new HashMap<>();
        ChatCatalog catalog=new ChatCatalog(memoryPrefs(values));
        assertFalse(catalog.hasPersonalChat());
        catalog.addProject("Work","owner/repo","dev",123L);
        String project=catalog.activeProject().id,ordinary=catalog.chatId();
        int projectCount=catalog.projects().size();
        catalog.openPersonalChat();
        catalog.openPersonalChat();
        assertEquals(ChatCatalog.PERSONAL_CHAT_ID,catalog.chatId());
        assertEquals(ChatCatalog.PERSONAL_CHAT_TITLE,catalog.chatName());
        assertEquals(project,catalog.activeProject().id);
        assertEquals(projectCount,catalog.projects().size());
        assertEquals("",catalog.projectForChat(catalog.chatId()));
        assertEquals("",catalog.activeChatProject().repository);
        assertEquals("",catalog.activeChatProject().branch);
        assertEquals(0L,catalog.activeChatProject().githubAccountId);
        assertTrue(catalog.chats("local").stream().noneMatch(item->ChatCatalog.isPersonalChat(item.id)));
        assertFalse(catalog.hiveProjectsJson().contains(ChatCatalog.PERSONAL_CHAT_ID));
        catalog.renameChat(ChatCatalog.PERSONAL_CHAT_ID,"Wrong");
        catalog.setArchived(ChatCatalog.PERSONAL_CHAT_ID,true);
        catalog.removeChat(ChatCatalog.PERSONAL_CHAT_ID);
        assertFalse(catalog.needsTitle(ChatCatalog.PERSONAL_CHAT_ID));
        assertEquals(ChatCatalog.PERSONAL_CHAT_TITLE,catalog.chatName());
        ChatCatalog reopened=new ChatCatalog(memoryPrefs(values));
        assertTrue(reopened.hasPersonalChat());
        assertEquals(ChatCatalog.PERSONAL_CHAT_ID,reopened.chatId());
        assertEquals(project,reopened.activeProject().id);
        reopened.selectProject(project);
        assertEquals(ordinary,reopened.chatId());
        assertEquals("owner/repo",reopened.activeChatProject().repository);
        reopened.openPersonalChat();
        assertEquals(ChatCatalog.PERSONAL_CHAT_ID,reopened.chatId());
        assertEquals("",reopened.activeChatProject().repository);
        org.json.JSONArray saved=new org.json.JSONArray(values.get("chat_catalog"));
        int reserved=0;for(int i=0;i<saved.length();i++)if(ChatCatalog.isPersonalChat(saved.getJSONObject(i).getString("id")))reserved++;
        assertEquals(1,reserved);
    }

    @Test public void projectNameFallsBackOnlyToVerifiedRepositoryLeaf(){
        assertEquals("EvoHime",ChatCatalog.newProjectName("  ","rkfsociety/EvoHime"));
        assertEquals("My project",ChatCatalog.newProjectName(" My project ","rkfsociety/EvoHime"));
        assertEquals("",ChatCatalog.newProjectName("",""));
        assertEquals("",ChatCatalog.newProjectName("","invalid"));
        ChatCatalog catalog=new ChatCatalog(memoryPrefs(new HashMap<>()));
        int before=catalog.projects().size();
        catalog.addProject("","rkfsociety/EvoHime","main",123L);
        assertEquals(before+1,catalog.projects().size());
        assertEquals("EvoHime",catalog.projectName());
        assertEquals("rkfsociety/EvoHime",catalog.activeProject().repository);
        catalog.addProject("","","",0L);
        assertEquals(before+1,catalog.projects().size());
    }
    @Test public void chatProjectLookupUsesImmutableIdentity(){
        ChatCatalog.Item item=new ChatCatalog.Item("a","Chat","project");
        assertEquals("project",ChatCatalog.projectForChat(Collections.singletonList(item.withName("New")),"a"));
        assertEquals("",ChatCatalog.projectForChat(Collections.singletonList(item),"other"));
    }
    @Test public void archiveIsSeparateAndKeepsIdentity(){
        ChatCatalog.Item active=new ChatCatalog.Item("a","Chat","project");
        ChatCatalog.Item archived=active.withArchived(true);
        assertEquals(active.id,archived.id);assertEquals(active.name,archived.name);
        assertEquals(active.project,archived.project);
        assertTrue(ChatCatalog.filtered(Collections.singletonList(archived),"project",false).isEmpty());
        assertEquals(archived,ChatCatalog.filtered(Collections.singletonList(archived),"project",true).get(0));
        assertEquals("a",ChatCatalog.chooseActiveId(Collections.singletonList(archived.withArchived(false)),"project",""));
    }
    @Test public void deletingOrArchivingSelectionDoesNotCreateAnotherChat(){
        ChatCatalog.Item a=new ChatCatalog.Item("a","First","p");
        ChatCatalog.Item b=new ChatCatalog.Item("b","Second","p");
        assertEquals("b",ChatCatalog.chooseActiveId(Arrays.asList(a.withArchived(true),b),"p","a"));
        assertEquals("",ChatCatalog.chooseActiveId(Collections.singletonList(a.withArchived(true)),"p","a"));
        assertEquals("",ChatCatalog.chooseActiveId(Collections.emptyList(),"p","a"));
    }
    @Test public void renameDoesNotRestoreArchivedChat(){
        ChatCatalog.Item item=new ChatCatalog.Item("a","Old","p",true).withName("New");
        assertTrue(item.archived);assertEquals("New",item.name);
        assertEquals("",ChatCatalog.chooseActiveId(Collections.singletonList(item),"other","a"));
    }
    @org.junit.Test public void projectBindingSurvivesRename(){
        ChatCatalog.Item item=new ChatCatalog.Item("p","Old","",false,"owner/repo","dev",123);
        ChatCatalog.Item renamed=item.withName("New");
        org.junit.Assert.assertEquals("owner/repo",renamed.repository);
        org.junit.Assert.assertEquals("dev",renamed.branch);
        org.junit.Assert.assertEquals(123L,renamed.githubAccountId);
        org.junit.Assert.assertEquals("",new ChatCatalog.Item("local","Local","").repository);
    }
    @Test public void scheduledChatsAppearUnderExactProjectAndPreserveUserMetadata() {
        Map<String,String> values=new HashMap<>();
        ChatCatalog catalog=new ChatCatalog(memoryPrefs(values));
        catalog.addProject("SweetColony","owner/repo","main",1);
        String project=catalog.activeProject().id,ordinary=catalog.chatId();
        String id="android-chat-00000000-0000-4000-8000-000000000001";
        HiveTaskHistory.ScheduledChat descriptor=new HiveTaskHistory.ScheduledChat(id,project,"Scheduled task","turn",100);
        assertTrue(catalog.mergeScheduledChats(Collections.singletonList(descriptor)));
        assertEquals(ordinary,catalog.chatId());
        assertEquals(project,catalog.activeProject().id);
        assertTrue(catalog.scheduledChat(id));assertEquals(project,catalog.projectForChat(id));
        assertEquals(1L,catalog.chats(project).stream().filter(item->item.id.equals(id)).count());
        catalog.renameChat(id,"My label");catalog.setArchived(id,true);catalog.removeChat(id);
        assertFalse(catalog.mergeScheduledChats(Collections.singletonList(descriptor)));
        ChatCatalog restored=new ChatCatalog(memoryPrefs(values));
        assertTrue(restored.scheduledChat(id));assertTrue(restored.archivedChat(id));
        assertEquals("My label",restored.archivedChats(project).get(0).name);
        assertEquals(ordinary,restored.chatId());
        assertFalse(restored.mergeScheduledChats(Arrays.asList(
            new HiveTaskHistory.ScheduledChat(ordinary,project,"Wrong title","turn",200),
            new HiveTaskHistory.ScheduledChat("android-chat-00000000-0000-4000-8000-000000000002","unknown","Wrong project","turn",200),
            new HiveTaskHistory.ScheduledChat(ChatCatalog.PERSONAL_CHAT_ID,project,"Personal","turn",200))));
        assertFalse(restored.scheduledChat(ordinary));
        assertFalse(restored.hasPersonalChat());
    }
}
