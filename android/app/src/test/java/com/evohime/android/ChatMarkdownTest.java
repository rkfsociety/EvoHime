package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ChatMarkdownTest {
    @Test public void formatsHeadingsEmphasisAndLists(){
        ChatMarkdown.DocumentText d=ChatMarkdown.parse("## Заголовок\n\n**Жирный** и *курсив*\n\n- один\n- два");
        assertEquals("Заголовок\n\nЖирный и курсив\n\n• один\n• два",d.text);
        assertTrue(d.ranges.stream().anyMatch(r->r.style==ChatMarkdown.Style.BOLD));
        assertTrue(d.ranges.stream().anyMatch(r->r.style==ChatMarkdown.Style.ITALIC));
        assertTrue(d.ranges.stream().anyMatch(r->r.style==ChatMarkdown.Style.HEADING));
    }
    @Test public void preservesCodeAndDoesNotInterpretRawHtml(){
        ChatMarkdown.DocumentText d=ChatMarkdown.parse("\u0060x\u0060\n\n    if x:\n        print(x)\n\n<div>raw</div>");
        assertTrue(d.text.contains("if x:\n    print(x)"));
        assertTrue(d.text.contains("<div>raw</div>"));
        assertTrue(d.ranges.stream().anyMatch(r->r.style==ChatMarkdown.Style.CODE_BLOCK));
        assertTrue(d.ranges.stream().anyMatch(r->r.style==ChatMarkdown.Style.CODE));
        for(ChatMarkdown.Range r:d.ranges){assertTrue(r.start>=0);assertTrue(r.end<=d.text.length());assertTrue(r.end>r.start);}
    }
    @Test public void nestedAndOrderedListsRemainReadable(){
        ChatMarkdown.DocumentText d=ChatMarkdown.parse("3. first\n4. second\n   - nested");
        assertEquals("3. first\n4. second\n    • nested",d.text);
    }
}
