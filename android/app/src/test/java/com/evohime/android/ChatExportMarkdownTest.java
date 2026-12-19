package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public final class ChatExportMarkdownTest {
    @Test public void retainsAllSectionsAndMetadata(){
        String summary="Статус: partial\n",chat="## Пользователь\n\nПривет 🌍\n";
        String events="{\"event\":{\"kind\":\"tool_error\",\"offset\":42}}\n";
        String result=ChatExportMarkdown.render("Чат\n1","Проект","0.0.128","UTC",
            summary,chat,events,"CORE_ERROR 1\n");
        assertTrue(result.startsWith("# Чат 1\n"));
        assertTrue(result.contains("Проект: Проект"));
        assertTrue(result.contains("EvoHime Android 0.0.128 · UTC"));
        assertTrue(result.contains(summary));
        assertTrue(result.contains(chat));
        assertTrue(result.contains("```jsonl\n"+events+"```"));
        assertTrue(result.contains("CORE_ERROR 1\n"));
    }

    @Test public void fencesCannotBeClosedByRecordedContent(){
        String result=ChatExportMarkdown.render("","","","","","","````\n","\n```\n");
        assertTrue(result.contains("`````jsonl\n````\n`````"));
        assertTrue(result.contains("````text\n\n```\n````"));
    }

    @Test public void masksCommonCredentialsInRecordedContent(){
        String token="ghp_abcdefghijklmnopqrstuvwxyz123456";
        String result=ChatExportMarkdown.render("","","","","",
            "token "+token+" Bearer abcdef123456 api_key=secretvalue123", "", "");
        assertFalse(result.contains(token));
        assertFalse(result.contains("abcdef123456"));
        assertFalse(result.contains("secretvalue123"));
        assertTrue(result.contains("[REDACTED]"));
    }
}
