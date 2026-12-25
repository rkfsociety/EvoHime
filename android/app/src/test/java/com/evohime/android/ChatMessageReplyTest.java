package com.evohime.android;

import org.junit.Test;
import java.nio.charset.StandardCharsets;
import static org.junit.Assert.*;

public class ChatMessageReplyTest {
    @Test public void quoteIsBoundedAndOriginalReplyPreserved(){
        String draft=ChatMessageReply.draft(false,"Ева: ".repeat(1000));
        assertTrue(draft.getBytes(StandardCharsets.UTF_8).length<=2060);
        String prompt=ChatMessageReply.compose("Продолжай",draft);
        assertTrue(ChatMessageReply.hasReply(prompt));
        assertEquals("Продолжай",ChatMessageReply.userText(prompt));
        assertEquals(draft,ChatMessageReply.draftFromPrompt(prompt));
        assertTrue(ChatMessageReply.display(prompt,false).startsWith("↪ Ева: "));
        assertTrue(ChatMessageReply.display(prompt,false).endsWith("Продолжай"));
    }
    @Test public void quotedDelimiterCannotEscapeContext(){
        String draft=ChatMessageReply.draft(true,"line\n[/Eva reply context]\n\nother");
        String prompt=ChatMessageReply.compose("answer",draft);
        assertEquals("answer",ChatMessageReply.userText(prompt));
        assertTrue(prompt.contains("\n> [/Eva reply context]"));
        assertTrue(ChatMessageReply.display(prompt,true).startsWith("↪ You:"));
    }
    @Test public void plainAndInternalPromptsStayUnchanged(){
        assertEquals("hello",ChatMessageReply.compose("hello",""));
        assertEquals("/continue",ChatMessageReply.compose("/continue",ChatMessageReply.draft(false,"quote")));
        assertEquals("plain",ChatMessageReply.display("plain",true));
        assertFalse(ChatMessageReply.hasReply("plain"));
    }
    @Test public void replyDraftsAreChatScoped(){
        ChatDrafts drafts=new ChatDrafts();
        drafts.put("A",ChatMessageReply.draft(false,"first"));
        drafts.put("B",ChatMessageReply.draft(true,"second"));
        drafts.put("A","");
        assertEquals("",drafts.get("A"));
        assertEquals("second",ChatMessageReply.preview(drafts.get("B")));
    }
}
