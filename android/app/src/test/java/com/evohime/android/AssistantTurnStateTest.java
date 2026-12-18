package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public final class AssistantTurnStateTest {
    @Test public void stableVoiceConversationAndExplicitRetry() {
        assertTrue(AssistantPrompt.CHAT_ID.matches("android-chat-[0-9a-f-]{36}"));
        AssistantTurnState state = new AssistantTurnState();
        assertNull(state.begin(" "));
        AssistantTurnState.Turn first = state.begin("  Привет  ");
        assertEquals("Привет", first.prompt);
        assertTrue(state.busy());
        assertNull(state.begin("Не потерять первый запрос"));
        assertTrue(state.finish(first, null, "", "Ева занята"));
        assertTrue(state.failed());
        AssistantTurnState.Turn retry = state.retry();
        assertNotSame(first, retry);
        assertEquals(first.id, retry.id);
        assertFalse(state.progress(first, "Старое событие"));
        assertFalse(state.finish(first, "Старый ответ", "", ""));
        assertTrue(state.busy());
        assertTrue(state.finish(retry, "Привет!", "Привет!", ""));
        assertEquals(first.id, state.answerId());
        assertEquals("Привет!", state.answer());
        assertNull(state.retry());
        AssistantTurnState.Turn next = state.begin("А что дальше?");
        assertNotEquals(first.id, next.id);
        assertFalse(state.finish(first, "старый результат", "", ""));
        assertTrue(state.busy());
        assertTrue(state.finish(next, "Ответ", "", ""));
        assertEquals("Ответ", state.answer());
        state.reset();
        assertEquals("", state.prompt());
    }

    @Test public void interruptedTurnRequiresExplicitRetryOrDiscard() {
        AssistantTurnState state = new AssistantTurnState();
        String id = "4cfd721e-c3ed-4e6f-a6e9-36982f606aca";
        assertFalse(state.restore("bad", "Вопрос"));
        assertTrue(state.restore(id, "Вопрос"));
        assertTrue(state.failed());
        assertFalse(state.busy());
        assertNull(state.begin("Другой вопрос"));
        assertFalse(state.restore(id, "Другой текст"));
        AssistantTurnState.Turn turn = state.retry();
        assertEquals(id, turn.id);
        assertEquals("Вопрос", turn.prompt);
        state.reset();
        assertTrue(state.busy());
        assertTrue(state.finish(turn, null, "", "Ошибка"));
        state.reset();
        assertFalse(state.failed());
        assertNotNull(state.begin("Новый вопрос"));
    }

    @Test public void localResultsDoNotDisplacePendingModelRequests() {
        AssistantTurnState state = new AssistantTurnState();
        assertTrue(state.localResult("Включи фонарик", "Фонарик включён.", true));
        assertEquals("Фонарик включён.", state.spoken());
        String localId = state.answerId();
        assertTrue(state.localResult("Таймер на 99 часов", "Уточните длительность.", false));
        assertNotEquals(localId, state.answerId());
        assertEquals("", state.spoken());
        AssistantTurnState.Turn turn = state.begin("Что дальше?");
        assertFalse(state.localResult("Громче", "Громкость 50%", true));
        assertTrue(state.finish(turn, null, "", "Ошибка"));
        assertFalse(state.localResult("Громче", "Громкость 50%", true));
        AssistantTurnState.Turn retry = state.retry();
        assertNotSame(turn, retry);
        assertEquals(turn.id, retry.id);
    }

    @Test public void callbackEpochRejectsStaleRecognizerEvents() {
        AssistantCallbackEpoch epoch = new AssistantCallbackEpoch();
        long first = epoch.next();
        assertTrue(epoch.current(first));
        epoch.invalidate();
        assertFalse(epoch.current(first));
        long next = epoch.next();
        assertTrue(epoch.current(next));
        assertFalse(epoch.current(first));
    }

    @Test public void speechChunksPreferSentenceBoundaries() {
        String text = "Первая фраза. Вторая фраза.";
        java.util.List<String> chunks = AssistantPrompt.speechChunks(text, 18);
        assertEquals(text, String.join("", chunks));
        assertEquals("Первая фраза.", chunks.get(0));
    }

    @Test public void speechChunksAcceptMaximumLimit() {
        String text = "Первая фраза. 😀 Вторая фраза.";
        assertEquals(java.util.List.of(text), AssistantPrompt.speechChunks(text, Integer.MAX_VALUE));
    }

    @Test public void speechChunksPreserveTextAndUnicode() {
        String text = "Привет мир 😀 ещё текст";
        java.util.List<String> chunks = AssistantPrompt.speechChunks(text, 8);
        assertEquals(text, String.join("", chunks));
        for (String part : chunks) {
            assertTrue(part.length() <= 8);
            assertFalse(Character.isHighSurrogate(part.charAt(part.length()-1)));
            assertFalse(Character.isLowSurrogate(part.charAt(0)));
        }
        assertTrue(AssistantPrompt.speechChunks(text, 1).isEmpty());
    }
}
