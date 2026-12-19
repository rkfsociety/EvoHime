package com.evohime.android;

/** Formats the same durable export sections into one UTF-8 Markdown document. */
final class ChatExportMarkdown {
    private ChatExportMarkdown() {}

    static String render(String title,String project,String version,String timestamp,
                         String summary,String chat,String events,String diagnostics) {
        StringBuilder out=new StringBuilder("# ").append(singleLine(title)).append("\n\n")
            .append("Проект: ").append(singleLine(project)).append("\n\n")
            .append("EvoHime Android ").append(singleLine(version)).append(" · ").append(singleLine(timestamp))
            .append("\n\n# Итоги задач\n\n").append(summary)
            .append("\n\n# Переписка и активность\n\n").append(chat)
            .append("\n\n# События JSONL\n\n");
        appendFence(out,"jsonl",events);
        out.append("\n# Диагностика Android и Core\n\n");
        appendFence(out,"text",diagnostics);
        return redactSecrets(out.toString());
    }

    // Mask common credential formats even when a user pasted them into the chat.
    private static final java.util.regex.Pattern TOKENS=java.util.regex.Pattern.compile(
        "(?i)\\b(?:github_pat_[a-z0-9_]{20,}|gh[pousr]_[a-z0-9]{20,}|sk-[a-z0-9_-]{16,})\\b");
    private static final java.util.regex.Pattern AUTH=java.util.regex.Pattern.compile(
        "(?i)(\\b(?:bearer|basic)\\s+)[a-z0-9._~+/=-]{8,}");
    private static final java.util.regex.Pattern ASSIGNMENT=java.util.regex.Pattern.compile(
        "(?i)((?:[\"']?(?:api[_-]?key|access[_-]?token|refresh[_-]?token|authorization|client[_-]?secret)[\"']?)\\s*[:=]\\s*[\"']?)([^\\s\"',;}&]{8,})");
    private static String redactSecrets(String text) {
        String safe=TOKENS.matcher(text).replaceAll("[REDACTED]");
        safe=AUTH.matcher(safe).replaceAll("$1[REDACTED]");
        return ASSIGNMENT.matcher(safe).replaceAll("$1[REDACTED]");
    }

    private static String singleLine(String value) {
        return value.replace('\n',' ').replace('\r',' ');
    }

    // Recorded content can itself contain Markdown fences.
    private static void appendFence(StringBuilder out,String language,String value) {
        int longest=0,run=0;
        for(int i=0;i<value.length();i++){
            if(value.charAt(i)=='`'){run++;longest=Math.max(longest,run);}
            else run=0;
        }
        StringBuilder marks=new StringBuilder();
        for(int i=0;i<Math.max(3,longest+1);i++)marks.append('`');
        String fence=marks.toString();
        out.append(fence).append(language).append('\n').append(value);
        if(!value.endsWith("\n"))out.append('\n');
        out.append(fence).append('\n');
    }
}
