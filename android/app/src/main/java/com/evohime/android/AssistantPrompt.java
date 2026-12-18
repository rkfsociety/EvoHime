package com.evohime.android;

import java.nio.charset.StandardCharsets;

/** Voice text and stable personal conversation identity shared by the assistant UI. */
final class AssistantPrompt {
    static final String OPEN_HISTORY = "com.evohime.android.action.ASSISTANT_HISTORY";
    static final String OPEN_SETTINGS = "com.evohime.android.action.ASSISTANT_SETTINGS";
    static final String CHAT_ID = "android-chat-4cfd721e-c3ed-4e6f-a6e9-36982f606aca";
    private AssistantPrompt() {}

    /** JNI replies use a real line feed, not the two literal characters backslash and n. */
    static String preparedText(String reply) {
        if (reply == null || !reply.startsWith("OK\n")) return "";
        String text = reply.substring(3);
        return text.trim().isEmpty() ? "" : text;
    }

    /** Split platform TTS input without breaking surrogate pairs or losing text. */
    static java.util.List<String> speechChunks(String value, int limit) {
        java.util.ArrayList<String> chunks = new java.util.ArrayList<>();
        if (value == null || limit < 2) return chunks;
        for (int start = 0; start < value.length();) {
            int end = start + Math.min(value.length() - start, limit);
            if (end < value.length()) {
                if (Character.isHighSurrogate(value.charAt(end - 1))
                        && Character.isLowSurrogate(value.charAt(end))) end--;
                int boundary = end;
                while (boundary > start + (end - start) / 2
                        && !Character.isWhitespace(value.charAt(boundary - 1))) boundary--;
                if (boundary > start + (end - start) / 2) end = boundary;
                // Prefer a complete sentence in the latter half of the chunk.
                int sentence = end;
                while (sentence > start + (end - start) / 2) {
                    char ch = value.charAt(sentence - 1);
                    if ((ch == '.' || ch == '!' || ch == '?' || ch == '\n')
                            && (sentence == value.length() || Character.isWhitespace(value.charAt(sentence)))) {
                        end = sentence;
                        break;
                    }
                    sentence--;
                }
            }
            chunks.add(value.substring(start, end));
            start = end;
        }
        return chunks;
    }

    static String normalize(String value) {
        if (value == null) return "";
        String text = value.trim();
        return text.isEmpty() || text.getBytes(StandardCharsets.UTF_8).length > 16000 ? "" : text;
    }
}
