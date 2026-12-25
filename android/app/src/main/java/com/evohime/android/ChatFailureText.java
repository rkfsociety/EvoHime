package com.evohime.android;

/** Safe user-facing explanations; do not infer a provider's root cause. */
final class ChatFailureText {
    private ChatFailureText(){}
    static String describeHivePublication(String error,boolean english){
        switch(error){
            case "publication_in_progress":
                return english?"Publishing changes…":"Публикуем изменения…";
            case "publication_uncertain_check_github":
                return english?"Publication is not confirmed. Check GitHub before resuming.":"Публикация не подтверждена. Проверьте GitHub перед возобновлением.";
            case "publication_confirmed_readback_pending":
                return english?"Commit published. Independent file verification is not confirmed.":"Коммит опубликован. Независимая проверка файлов ещё не подтверждена.";
            case "publication_confirmed_ci_pending":
                return english?"Files verified. CI is not confirmed yet.":"Файлы проверены. Результат CI ещё не подтверждён.";
            case "publication_confirmed_ci_failed":
                return english?"Files verified, but a CI check failed.":"Файлы проверены, но в CI есть ошибки.";
            case "publication_verified_cycle_incomplete":
                return english?"Publication verified. Cycle completion was not confirmed.":"Публикация проверена. Завершение цикла не подтверждено.";
            default:return error;
        }
    }
    static String describe(String error){
        if(error==null||error.trim().isEmpty())return "Не удалось выполнить запрос. Можно повторить его или отменить очередь.";
        if(error.startsWith("Ошибка провайдера: provider_api"))
            return "Провайдер отклонил запрос. Точная причина неизвестна. История сохранена; повтор может расходовать токены.";
        return error;
    }
}
