package com.evohime.android;

/** Stable page IDs used by the Activity and saved state; visual order is independent. */
final class MobileNavigation {
    private MobileNavigation() {}
    // Saved instance state can outlive the process. Only a recreation within
    // this process may restore the visible screen.
    private static final String PROCESS_SESSION=java.util.UUID.randomUUID().toString();
    static String processSession(){return PROCESS_SESSION;}
    static boolean liveRecreation(String saved,String current){
        return saved!=null&&!saved.isEmpty()&&saved.equals(current);
    }
    static int initialPage(boolean live,int savedPage){return live?restorePage(savedPage):0;}
    static boolean restoreChat(boolean live,boolean regularLaunch,int page,String selected,String saved){
        return live&&regularLaunch&&page==0&&selected!=null&&!selected.isEmpty()&&selected.equals(saved);
    }
    static final int TASKS=5;
    private static final String[] LABELS={"Чаты","Улей","Агенты","Модули","Настройки","Задачи"};
    static int[] order(){return new int[]{1,2,0,TASKS,4};}
    static int restorePage(int page){return page==3?4:page>=0&&page<=TASKS?page:0;}
    static boolean isPrimary(int page){return page==0;}
    static String label(int page){return LABELS[page];}
}
