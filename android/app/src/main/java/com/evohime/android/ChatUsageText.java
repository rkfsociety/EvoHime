package com.evohime.android;

import org.json.JSONObject;
import java.util.Locale;

final class ChatUsageText {
    private ChatUsageText(){}
    static String format(JSONObject data){
        long requests=data.optLong("requests");
        if(requests==0)return "";
        String tokens="Токены: "+data.optLong("input")+" → "+data.optLong("output")+" · кеш "+data.optLong("cached");
        if(data.optLong("cache_unknown")>0)tokens+="*";
        String price=data.optLong("priced")==0?"Стоимость неизвестна":String.format(Locale.US,"≈ $%.6f–$%.6f",data.optLong("min_nanos")/1e9,data.optLong("max_nanos")/1e9);
        if(data.optLong("missing")>0||data.optLong("unknown_price")>0)price+=" · неполные данные";
        return tokens+"\n"+price;
    }
}
