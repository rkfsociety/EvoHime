package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

public class ChatTitleTest {
    @Test public void unnamedIsOnlyAPlaceholder(){
        assertEquals("Новый чат",ChatTitle.display(""));
        assertEquals("Мой проект",ChatTitle.display("Мой проект"));
    }
    @Test public void modelTitleIsSingleLineAndUnquoted(){
        assertEquals("Настройка Евы",ChatTitle.clean("  «Настройка Евы»\nДополнительный текст"));
        assertEquals("Тестирование Android",ChatTitle.clean("**Тестирование Android**"));
    }
    @Test public void emptyAndOversizedTitlesAreSafe(){
        assertEquals("",ChatTitle.clean(" \n "));
        assertEquals("",ChatTitle.clean(null));
        String title=ChatTitle.clean("а".repeat(79)+"🚀"+"а");
        assertTrue(title.length()<=80);
        assertEquals("а".repeat(79),title);
    }
}
