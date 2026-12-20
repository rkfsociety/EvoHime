package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.assertEquals;

public final class AssistantPromptTest {
    @Test public void acceptsNativeVoiceReplyWithRealLineFeed() {
        assertEquals("Ева, привет", AssistantPrompt.preparedText("OK\nЕва, привет"));
        assertEquals("Ответ\nВторая строка", AssistantPrompt.preparedText("OK\nОтвет\nВторая строка"));
    }

    @Test public void rejectsMalformedOrFailedVoiceReplies() {
        assertEquals("", AssistantPrompt.preparedText(null));
        assertEquals("", AssistantPrompt.preparedText("OK\\nЕва"));
        assertEquals("", AssistantPrompt.preparedText("ERR\nVoice permission denied"));
        assertEquals("", AssistantPrompt.preparedText("OK"));
        assertEquals("", AssistantPrompt.preparedText("OK\n   "));
    }

    @Test public void refusesEmptyAndOversizedInput() {
        assertEquals("", AssistantPrompt.normalize(null));
        assertEquals("", AssistantPrompt.normalize("   "));
        assertEquals("", AssistantPrompt.normalize("я".repeat(9000)));
    }

    @Test public void preservesShortUnicodeAssistantCommands() {
        assertEquals("Ева, открой приложение", AssistantPrompt.normalize("  Ева, открой приложение  "));
        assertEquals("Привет", AssistantPrompt.normalize("Привет"));
    }

    @Test public void preservesSpokenTextWithoutChangingTheRequest() {
        assertEquals("Ева, проверь проект", AssistantPrompt.normalize("  Ева, проверь проект  "));
        assertEquals("Hello", AssistantPrompt.normalize("Hello"));
    }

    @Test public void speechTextKeepsWordingAndRemovesMarkdownDecoration() {
        assertEquals("", AssistantPrompt.speechText(null));
        assertEquals("", AssistantPrompt.speechText("   "));
        assertEquals("Обычный ответ без разметки", AssistantPrompt.speechText("Обычный ответ без разметки"));
        assertEquals("Заголовок\nТекст параграфа.", AssistantPrompt.speechText("## Заголовок\nТекст параграфа."));
        assertEquals("Первый пункт\nВторой пункт", AssistantPrompt.speechText("- Первый пункт\n* Второй пункт"));
        assertEquals("Один\nДва", AssistantPrompt.speechText("1. Один\n2. Два"));
        assertEquals("Цитата", AssistantPrompt.speechText("> Цитата"));
        assertEquals("важно и тоже важно", AssistantPrompt.speechText("**важно** и __тоже важно__"));
        assertEquals("код", AssistantPrompt.speechText("`код`"));
        assertEquals("код\nвторая строка", AssistantPrompt.speechText("```rust\nкод\nвторая строка\n```"));
        assertEquals("ссылка", AssistantPrompt.speechText("[ссылка](https://example.com)"));
        assertEquals("", AssistantPrompt.speechText("![картинка](https://example.com/a.png)"));
        assertEquals("зачёркнуто", AssistantPrompt.speechText("~~зачёркнуто~~"));
        assertEquals("До\nПосле", AssistantPrompt.speechText("До\n---\nПосле"));
    }

    @Test public void speechTextDoesNotDamageOrdinaryPunctuationAndMath() {
        assertEquals("2*2=4 и 3_4", AssistantPrompt.speechText("2*2=4 и 3_4"));
        assertEquals("a_b_c", AssistantPrompt.speechText("a_b_c"));
        assertEquals("Это не список: - не пункт", AssistantPrompt.speechText("Это не список: - не пункт"));
        assertEquals("C# и F# — языки", AssistantPrompt.speechText("C# и F# — языки"));
        assertEquals("Привет, Ева!", AssistantPrompt.speechText("Привет, Ева!"));
        assertEquals("Строка 1\n\nСтрока 2", AssistantPrompt.speechText("Строка 1\n\n\n\nСтрока 2"));
        assertEquals("Отступ убран", AssistantPrompt.speechText("   Отступ убран   "));
    }

    @Test public void speechTextNeverChangesTheOriginalAnswer() {
        String original = "**Жирный** и `код`";
        AssistantPrompt.speechText(original);
        assertEquals("**Жирный** и `код`", original);
    }
}
