package com.evohime.android;

final class ProviderKeyStatus {
    static String label(boolean saved, boolean replacementEntered) {
        if (replacementEntered) return "Новый ключ введён, но ещё не сохранён. Нажмите «Сохранить ключ и модель».";
        if (saved) return "API-ключ сохранён в Android Keystore. Пустое поле не удаляет его.";
        return "API-ключ не сохранён. Введите его и нажмите «Сохранить ключ и модель».";
    }

    private ProviderKeyStatus() {}
}
