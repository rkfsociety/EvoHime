package com.evohime.android;

/** Safe user-facing explanations; do not infer a provider's root cause. */
final class ChatFailureText {
    private ChatFailureText(){}
    static String describe(String error){
        if(error==null||error.trim().isEmpty())return "Не удалось выполнить запрос. Можно повторить его или отменить очередь.";
        if(error.startsWith("Ошибка провайдера: provider_api"))
            return "Провайдер отклонил запрос. Точная причина неизвестна. История сохранена; повтор может расходовать токены.";
        return error;
    }
}
