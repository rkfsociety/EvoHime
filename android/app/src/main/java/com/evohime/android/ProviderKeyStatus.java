package com.evohime.android;

final class ProviderKeyStatus {
    /** LiteRouter uses named credentials; do not show the generic key editor too. */
    static boolean usesNamedKeys(RouterProvider provider) { return provider==RouterProvider.LITEROUTER; }

    static String label(boolean saved, boolean replacementEntered) {
        if (replacementEntered) return "Новый ключ введён, но ещё не сохранён. Нажмите «Сохранить ключ».";
        if (saved) return "API-ключ сохранён в Android Keystore.";
        return "API-ключ не сохранён. Введите его и нажмите «Сохранить ключ».";
    }

    private ProviderKeyStatus() {}
}
