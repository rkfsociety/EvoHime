package com.evohime.android;

/** Layout and credential-status labels; never accepts or exposes secret values. */
final class SettingsPresentation {
    private SettingsPresentation(){}
    static int moduleColumns(int screenWidthDp,float fontScale){
        return screenWidthDp>=360&&fontScale<=1.15f?2:1;
    }
    static String providerSummary(String providerId,boolean keySaved){
        String name;
        switch(providerId){
            case "literouter": name="LiteRouter";break;
            case "unorouter": name="UnoRouter";break;
            case "deepseek": name="DeepSeek";break;
            case "routmy": case "rout.my": name="rout.my";break;
            default:name=providerId;
        }
        return name+" · "+(keySaved?"ключ сохранён":"нужен ключ");
    }
}
