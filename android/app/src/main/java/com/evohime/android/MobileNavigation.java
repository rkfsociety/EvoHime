package com.evohime.android;

/** Stable page IDs used by the Activity and saved state; visual order is independent. */
final class MobileNavigation {
    private MobileNavigation() {}
    private static final String[] LABELS={"Ева","Улей","Агенты","Модули","Настройки"};
    static int[] order(){return new int[]{1,2,0,4};}
    static int restorePage(int page){return page==3?4:page>=0&&page<=4?page:0;}
    static boolean isPrimary(int page){return page==0;}
    static String label(int page){return LABELS[page];}
}
