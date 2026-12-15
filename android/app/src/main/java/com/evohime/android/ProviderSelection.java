package com.evohime.android;

/** Independent UI selections: credentials in settings, inference in the composer. */
final class ProviderSelection {
    private RouterProvider chat,settings;
    ProviderSelection(RouterProvider chat,RouterProvider settings){this.chat=chat;this.settings=settings;}
    RouterProvider chat(){return chat;}
    RouterProvider settings(){return settings;}
    boolean selectChat(RouterProvider next){if(chat==next)return false;chat=next;return true;}
    boolean selectSettings(RouterProvider next){if(settings==next)return false;settings=next;return true;}
    boolean affectsChatCatalog(RouterProvider edited){return edited==chat;}
}
