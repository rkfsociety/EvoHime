package com.evohime.android;

import org.json.JSONObject;
import java.util.Locale;

final class ChatUsageText {
    private ChatUsageText(){}
    static String format(JSONObject data){
        long requests=data.optLong("requests");
        if(requests==0)return "";
        long input=data.optLong("input"),cached=data.optLong("cached");
        String tokens="Токены: "+input+" → "+data.optLong("output")+" · кеш "+cached;
        if(data.optLong("cache_unknown")>0)tokens+="*";
        else if(input>0)tokens+=String.format(Locale.US," (%.1f%%)",100.0*cached/input);
        String price=data.optLong("priced")==0?"Стоимость неизвестна":(data.optLong("min_nanos")==data.optLong("max_nanos")?String.format(Locale.US,"≈ $%.6f",data.optLong("min_nanos")/1e9):String.format(Locale.US,"≈ $%.6f–$%.6f",data.optLong("min_nanos")/1e9,data.optLong("max_nanos")/1e9));
        if(data.optLong("missing")>0||data.optLong("unknown_price")>0)price+=" · неполные данные";
        return "Запросов модели: "+requests+"\n"+tokens+"\n"+price;
    }
}
