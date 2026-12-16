package com.evohime.android;

import android.content.pm.PackageInstaller;

/** Session-scoped results: only the installer request currently owned by Eva is accepted. */
final class UpdateInstallState {
    static final String SESSION_KEY="install_session_id";
    static final String CALLBACK_SESSION="eva_install_session_id";
    private UpdateInstallState(){}
    static boolean matches(int expected,int callback,int reported){
        return expected>=0&&expected==callback&&expected==reported;
    }
    static boolean isTerminal(int status){
        return status!=Integer.MIN_VALUE&&status!=PackageInstaller.STATUS_PENDING_USER_ACTION;
    }
    static String resultMessage(int status){
        if(status==PackageInstaller.STATUS_SUCCESS)return "Установка завершена. Откройте новую версию Евы.";
        if(status==PackageInstaller.STATUS_FAILURE_ABORTED)return "Установка отменена. Скачанное обновление сохранено.";
        if(status==PackageInstaller.STATUS_FAILURE_STORAGE)return "Не хватает места для установки. Обновление сохранено.";
        return "Не удалось установить обновление. Повторите попытку.";
    }
}
