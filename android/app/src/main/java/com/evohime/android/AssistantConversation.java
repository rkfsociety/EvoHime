package com.evohime.android;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Handler;
import android.os.Looper;

/** Same-process voice front end to the existing native chat runtime. No Activity launch. */
final class AssistantConversation {
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final AssistantTurnState STATE = new AssistantTurnState();
    private static Runnable observer;
    private static RouterProvider activeProvider;
    static boolean credentialInUse(RouterProvider provider){
        return STATE.busy()&&(activeProvider==null||activeProvider==provider);
    }

    private AssistantConversation() {}
    static AssistantTurnState state() { return STATE; }
    static void observe(Runnable listener) { observer = listener; }
    static void removeObserver(Runnable listener) { if (observer == listener) observer = null; }
    private static void notifyObserver() { if (observer != null) observer.run(); }
    private static SharedPreferences pending(Context context) {
        return context.getApplicationContext().getSharedPreferences("assistant_pending", Context.MODE_PRIVATE);
    }

    // One bounded pending intent, no response cache, credentials or grants.
    // The Rust journal remains authoritative for accepted turns and answers.
    static void restore(Context context) {
        SharedPreferences store = pending(context);
        if (STATE.restore(store.getString("turn", ""), store.getString("prompt", ""))) notifyObserver();
    }

    static boolean resetDisplay(Context context) {
        if (STATE.busy()) return false;
        if (!pending(context).edit().clear().commit()) return false;
        STATE.reset();
        notifyObserver();
        return true;
    }

    // Local command results are UI-only and never enter the model or durable replay queue.
    static void localResult(String prompt, String message, boolean completed) {
        if (STATE.localResult(prompt, message, completed)) notifyObserver();
    }

    static void submit(Context context, String prompt) {
        restore(context);
        AssistantTurnState.Turn turn = STATE.begin(prompt);
        if (turn != null) dispatch(context, turn);
    }

    static void retry(Context context) {
        restore(context);
        AssistantTurnState.Turn turn = STATE.retry();
        if (turn != null) dispatch(context, turn);
    }

    private static void dispatch(Context context, AssistantTurnState.Turn turn) {
        notifyObserver();
        Context app = context.getApplicationContext();
        if (!pending(app).edit().putString("turn", turn.id).putString("prompt", turn.prompt).commit()) {
            finish(turn, null, "", "Не удалось сохранить запрос. Повторите попытку.");
            return;
        }
        // Activity.getPreferences() uses its simple class name; the session
        // service runs in that same process, so current settings remain coherent.
        SharedPreferences prefs = AssistantProfile.preferences(app);
        AssistantProfile profile = AssistantProfile.read(app);
        RouterProvider provider = profile.provider;
        activeProvider=provider;
        ProviderKeys.CredentialRef credential=ProviderKeys.capture(app,provider);
        String model = profile.model;
        String effort = profile.effort.id;
        boolean memory = prefs.getBoolean("automatic_memory_enabled", true);
        boolean tools = AssistantProfile.useDeveloperTools(prefs.getBoolean(AssistantProfile.QUICK, false));
        boolean network = prefs.getBoolean(AssistantProfile.PUBLIC_SEARCH, true);
        if (model.trim().isEmpty() || credential==null) {
            finish(turn, null, "", "Настройте модель и API-ключ в Еве, затем повторите запрос.");
            return;
        }
        try {
            DiagnosticLog.initialize(app);
            EvaBackgroundService.execute(app, () -> {
                String reply = null, speech = "", error = "Не удалось выполнить запрос. Можно повторить.";
                try {
                    if (!NativeBridge.initialize(app)) {
                        error = "Не удалось подготовить безопасное соединение.";
                    } else {
                        String prompt = AssistantPrompt.normalize(AssistantPrompt.preparedText(
                            NativeBridge.voiceRequest("voice.input_prepare", turn.prompt)));
                        if (prompt.isEmpty()) {
                            error = "Не удалось подготовить голосовой запрос.";
                        } else {
                            String key = ProviderKeys.loadExact(app,credential);
                            // The personal assistant never inherits an authenticated GitHub
                            // account, project binding, or automatic publication grant.
                            String result = NativeBridge.chat(key, model, prompt,
                                app.getFilesDir().getAbsolutePath(), turn.id, AssistantPrompt.CHAT_ID,
                                "local", provider.id, effort, memory, tools, network, "", "", false, false,
                                (kind, detail) -> {
                                    String label = progressLabel(kind, detail);
                                    if (label != null) MAIN.post(() -> {
                                        if (STATE.progress(turn, label)) notifyObserver();
                                    });
                                });
                            reply = AssistantPrompt.preparedText(result);
                            if (reply.isEmpty()) {
                                reply = null;
                                if ("ERR\nДругой запрос уже выполняется".equals(result))
                                    error = "Ева занята другим запросом. Повторите после его завершения.";
                            } else {
                                try {
                                    // Only the spoken copy loses Markdown decoration;
                                    // the durable answer above stays verbatim for the chat history.
                                    speech = AssistantPrompt.speechText(AssistantPrompt.preparedText(
                                        NativeBridge.voiceRequest("voice.output_prepare", reply)));
                                } catch (Exception | LinkageError ignored) {
                                    // The text answer is already durable and must remain visible.
                                }
                            }
                        }
                    }
                } catch (Exception | LinkageError ignored) {
                    // Provider diagnostics remain in Core; don't expose credentials or raw errors.
                }
                final String answer = reply, spoken = speech, failure = error;
                MAIN.post(() -> {
                    // A replay of this same turn after a crash returns the durable answer.
                    if (STATE.finish(turn, answer, spoken, failure)) {
                        if (answer != null) pending(app).edit().clear().commit();
                        notifyObserver();
                    }
                });
            });
        } catch (RuntimeException | LinkageError ignored) {
            finish(turn, null, "", "Не удалось запустить помощника. Повторите запрос.");
        }
    }

    static String progressLabel(String kind, String detail) {
        if ("tool_start".equals(kind) || "tool_started".equals(kind) || "tool".equals(kind) || "tool_call".equals(kind)) {
            if ("web_search".equals(detail)) return "Ева ищет в интернете…";
            if ("web_open".equals(detail)) return "Ева читает источник…";
        }
        switch (kind) {
            case "accepted": return "Запрос принят";
            case "model": case "provider_request": case "model_request": return "Ева думает…";
            case "tool_start": case "tool_started": case "tool": case "tool_call": return "Ева выполняет действие…";
            case "tool_ok": return "Действие выполнено…";
            case "tool_error": return "Проверяю результат действия…";
            case "saving": return "Сохраняю ответ…";
            default: return null;
        }
    }

    private static void finish(AssistantTurnState.Turn turn, String answer, String spoken, String failure) {
        if (STATE.finish(turn, answer, spoken, failure)) notifyObserver();
    }
}
