package com.evohime.android;

/** Stable page IDs used by the Activity and saved state; visual order is independent. */
final class MobileNavigation {
    private MobileNavigation() {}
    static final int TASKS=5;
    private static final String[] LABELS={"Чаты","Улей","Агенты","Модули","Настройки","Задачи"};
    static int[] order(){return new int[]{1,2,0,TASKS,4};}
    static int restorePage(int page){return page==3?4:page>=0&&page<=TASKS?page:0;}
    static boolean isPrimary(int page){return page==0;}
    static String label(int page){return LABELS[page];}
}
