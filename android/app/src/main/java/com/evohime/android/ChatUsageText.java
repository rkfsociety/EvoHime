package com.evohime.android;

import org.json.JSONObject;
import java.util.Locale;

final class ChatUsageText {
    private ChatUsageText(){}
    static String format(JSONObject data,boolean expanded){
        return format(data.optLong("requests"),data.optLong("missing"),data.optLong("input"),
                data.optLong("output"),data.optLong("cached"),data.optLong("cache_unknown"),
                data.optLong("priced"),data.optLong("unknown_price"),data.optLong("min_nanos"),
                data.optLong("max_nanos"),expanded);
    }
    private static String count(long value){
        return String.format(Locale.US,"%,d",value).replace(',', ' ');
    }
    static String format(long requests,long missing,long input,long output,long cached,
                         long cacheUnknown,long priced,long unknownPrice,long minNanos,
                         long maxNanos,boolean expanded){
        if(requests<=0)return "";
        long reported=Math.max(0,requests-missing);
        long cacheReported=Math.max(0,reported-cacheUnknown);
        long total=input>Long.MAX_VALUE-output?Long.MAX_VALUE:input+output;
        String suffix=missing>0?" (неполные данные)":"";
        String tokens=reported==0?"Токены: нет данных":
                "Токены: "+count(total)+suffix+"\nВход: "+count(input)+" · выход: "+count(output);
        String cache;
        if(cacheReported==0)cache="Кеш: нет данных";
        else if(cacheUnknown>0||missing>0)cache="Из кеша: "+count(cached)+" (неполные данные)";
        else cache="Из кеша: "+count(cached)+(input>0?String.format(Locale.US," (%.1f%%)",100.0*cached/input):"");
        String price=priced==0?"Стоимость неизвестна":(minNanos==maxNanos?
                String.format(Locale.US,"≈ $%.6f",minNanos/1e9):
                String.format(Locale.US,"≈ $%.6f–$%.6f",minNanos/1e9,maxNanos/1e9));
        if(missing>0||unknownPrice>0)price+=" · неполные данные";
        String result="Запросов модели: "+count(requests)+"\n"+tokens+"\n"+cache;
        // Unknown/zero price adds noise to the activity bubble. The raw inspector
        // and exported trace retain the original structured cost statistics.
        if(priced>0&&(minNanos>0||maxNanos>0))result+="\n"+price;
        if(expanded){
            String uncached=reported>0&&missing==0&&cacheUnknown==0?
                    count(Math.max(0,input-cached)):"нет полных данных";
            result+="\nВход без кеша: "+uncached+
                    "\nОтветы со статистикой: "+count(reported)+" / "+count(requests)+
                    "\nОтветы с данными кеша: "+count(cacheReported)+" / "+count(requests);
        }
        return result;
    }
}
