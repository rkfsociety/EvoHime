package com.evohime.android;

import java.nio.charset.StandardCharsets;

/** One-shot, explicitly spoken input; the existing chat queue owns execution. */
final class AssistantPrompt {
    static final String ACTION = "com.evohime.android.action.ASSISTANT_PROMPT";
    static final String EXTRA_TEXT = "com.evohime.android.extra.ASSISTANT_TEXT";
    private AssistantPrompt() {}

    static String normalize(String value) {
        if (value == null) return "";
        String text = value.trim();
        return text.isEmpty() || text.getBytes(StandardCharsets.UTF_8).length > 16000 ? "" : text;
    }
}
