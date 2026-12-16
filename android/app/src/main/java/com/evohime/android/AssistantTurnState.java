package com.evohime.android;

import java.util.UUID;

/** Main-thread presentation state. Durable admission and history belong to Rust. */
final class AssistantTurnState {
    static final class Turn {
        final String id, prompt;
        Turn(String prompt) { this.id = UUID.randomUUID().toString(); this.prompt = prompt; }
    }

    private Turn turn;
    private boolean busy, failed;
    private String answer = "", spoken = "", status = "Готова слушать";

    Turn begin(String prompt) {
        String normalized = AssistantPrompt.normalize(prompt);
        if (busy || normalized.isEmpty()) return null;
        turn = new Turn(normalized);
        return start();
    }

    Turn retry() {
        if (busy || !failed || turn == null) return null;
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
