package com.evohime.android;

import java.util.UUID;

/** Main-thread presentation state. Durable admission and history belong to Rust. */
final class AssistantTurnState {
    static final class Turn {
        final String id, prompt;
        Turn(String prompt) { this(UUID.randomUUID().toString(), prompt); }
        Turn(String id, String prompt) { this.id = id; this.prompt = prompt; }
    }

    private Turn turn;
    private boolean busy, failed;
    private String answer = "", spoken = "", status = "Готова слушать";

    Turn begin(String prompt) {
        String normalized = AssistantPrompt.normalize(prompt);
        if (busy || failed || normalized.isEmpty()) return null;
        turn = new Turn(normalized);
        return start();
    }

    boolean restore(String id, String prompt) {
        if (turn != null || busy || failed) return false;
        String normalized = AssistantPrompt.normalize(prompt);
        if (normalized.isEmpty() || id == null) return false;
        try {
            if (!UUID.fromString(id).toString().equals(id)) return false;
        } catch (IllegalArgumentException error) { return false; }
        turn = new Turn(id, normalized);
        failed = true;
        status = "Есть незавершённый запрос. Повторить или убрать?";
        return true;
    }

    Turn retry() {
        if (busy || !failed || turn == null) return null;
        turn = new Turn(turn.id, turn.prompt);
        return start();
    }

    private Turn start() {
        busy = true;
        failed = false;
        answer = spoken = "";
        status = "Ева обрабатывает запрос…";
        return turn;
    }

    boolean progress(Turn expected, String message) {
        if (!busy || turn != expected) return false;
        status = message;
        return true;
    }

    boolean finish(Turn expected, String reply, String speech, String error) {
        if (!busy || turn != expected) return false;
        busy = false;
        failed = reply == null || reply.trim().isEmpty();
        answer = failed ? "" : reply;
        spoken = failed || speech == null ? "" : speech;
        status = failed ? error : "Готова к следующему вопросу";
        return true;
    }

    boolean localResult(String prompt, String message, boolean completed) {
        String normalized = AssistantPrompt.normalize(prompt);
        if (busy || failed || normalized.isEmpty() || message == null || message.trim().isEmpty()) return false;
        turn = new Turn(normalized);
        answer = message;
        spoken = completed ? message : "";
        status = message;
        return true;
    }

    void reset() {
        if (busy) return;
        turn = null;
        failed = false;
        answer = spoken = "";
        status = "Готова слушать";
    }

    boolean busy() { return busy; }
    boolean failed() { return failed; }
    String prompt() { return turn == null ? "" : turn.prompt; }
    String answer() { return answer; }
    String spoken() { return spoken; }
    String status() { return status; }
    String answerId() { return answer.isEmpty() || turn == null ? "" : turn.id; }
}
