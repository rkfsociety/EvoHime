package com.evohime.android;

import java.util.Locale;

/** Pure helpers for filtering and presenting safe GitHub picker information. */
final class GithubPicker {
    static boolean matches(String label,String query){
        return label.toLowerCase(Locale.ROOT).contains(query.trim().toLowerCase(Locale.ROOT));
    }
    static boolean validRepository(String repository){
        if(repository==null||!repository.matches("[A-Za-z0-9._-]{1,39}/[A-Za-z0-9._-]{1,100}"))return false;
        for(String part:repository.split("/"))if(part.equals(".")||part.equals(".."))return false;
        return true;
    }
    static String error(String response,String fallback){
        if(response==null||!response.startsWith("ERR\n"))return fallback;
        String code=response.substring(4).split(":",2)[0];
        switch(code){
            case "github_auth_failed":return "Войдите в GitHub повторно";
            case "github_project_binding_required":return "Подключите репозиторий к текущему проекту перед публикацией";
            case "github_project_target_mismatch":return "Репозиторий или ветка не совпадают с привязкой проекта";
            case "github_head_changed":return "Ветка изменилась. Попросите Еву заново подготовить правки.";
            case "github_review_too_large":return "Изменения слишком большие для безопасного просмотра. Разделите задачу.";
            case "github_no_changes":return "Нет изменений для публикации";
            case "github_non_text":
            case "github_unsupported_file_type":return "Этот тип файла нельзя безопасно проверить";
            case "github_tree_truncated":return "Не удалось получить полное дерево файлов. Публикация отменена.";
            case "github_not_found":return "Репозиторий или ветка недоступны";
            case "github_workflow_permission":return "Нет права изменять GitHub Actions. Войдите заново с разрешением workflow или используйте токен с правом Workflows: write.";
            case "github_no_saved_plan":return "Сохранённый план недоступен или уже закрыт.";
            case "github_publication_busy":return "Публикация уже выполняется.";
            case "github_permission_or_rate_limit":return "GitHub отклонил запрос: проверьте права или лимит";
            case "github_rate_limit":return "Лимит GitHub исчерпан. Повторите позже";
            case "github_conflict_or_validation":return "GitHub не принял запрос: проверьте репозиторий и ветку";
            case "github_invalid_scope":
            case "github_invalid_repository":return "Неверное имя репозитория или ветки";
            case "github_network_error":
            case "github_timeout_check_remote":return "Не удалось связаться с GitHub";
            default:return fallback;
        }
    }
    static boolean pollCi(int total,int active,int remaining,boolean verificationPending){
        return remaining>0&&(total==0||active>0||verificationPending);
    }
}
