package com.evohime.android;

import org.junit.Test;
import java.util.Arrays;
import java.util.Collections;
import static org.junit.Assert.*;

public class ChatCatalogStateTest {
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
}
