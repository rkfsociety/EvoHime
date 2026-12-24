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
    @Test public void initialTitleUsesSubmittedPromptNotRecoveryCommand(){
        assertEquals("Проверить файлы проекта и исправить ошибку",ChatTitle.fromSubmittedPrompt("Проверить файлы проекта и исправить ошибку затем опубликовать"));
        assertEquals("",ChatTitle.fromSubmittedPrompt("/continue"));
        assertEquals("",ChatTitle.fromSubmittedPrompt("   "));
        assertTrue(ChatTitle.fromSubmittedPrompt("а".repeat(90)).length()<=48);
    }
}
