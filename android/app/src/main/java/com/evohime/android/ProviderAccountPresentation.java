package com.evohime.android;

import org.json.JSONArray;
import org.json.JSONObject;

/** Formats only the typed account projection supplied by the Rust gateway. */
final class ProviderAccountPresentation {
    private ProviderAccountPresentation(){}
    static String cabinet(RouterProvider route){
        switch(route){
            case ROUTMY:return "https://rout.my/dashboard";
            case UNOROUTER:return "https://unorouter.com/ru/%D0%BD%D0%B0%D1%81%D1%82%D1%80%D0%BE%D0%B9%D0%BA%D0%B8";
            case DEEPSEEK:return "https://platform.deepseek.com/";
            default:return "";
        }
    }
    static boolean supportsSnapshot(RouterProvider route){
        return route==RouterProvider.DEEPSEEK||route==RouterProvider.UNOROUTER;
    }
    private static String text(boolean en,String ru,String english){return en?english:ru;}
    static String format(RouterProvider route,JSONObject snapshot,boolean en) throws Exception{
        if(!route.id.equals(snapshot.getString("kind")))throw new IllegalArgumentException("Account scope mismatch");
        if(route==RouterProvider.DEEPSEEK){
            JSONArray balances=snapshot.getJSONArray("balances");
            if(balances.length()==0)throw new IllegalArgumentException("No balances");
            StringBuilder result=new StringBuilder(text(en,"Баланс","Balance"));
            for(int i=0;i<balances.length();i++){
                JSONObject row=balances.getJSONObject(i);
                result.append("\n").append(row.getString("total")).append(" ").append(row.getString("currency"));
            }
            if(!snapshot.getBoolean("available"))result.append("\n").append(text(en,"Недостаточно средств для запросов","Insufficient balance for requests"));
            return result.toString();
        }
        if(route==RouterProvider.UNOROUTER){
            if(snapshot.getBoolean("unlimited"))return text(en,"Квота ключа · без установленного ограничения","Key quota · no configured cap");
            return text(en,"Квота ключа","Key quota")+"\n"+text(en,"Осталось","Remaining")+" · "+snapshot.getLong("remaining")+" / "+snapshot.getLong("granted")+
                "\n"+text(en,"Использовано","Used")+" · "+snapshot.getLong("used");
        }
        throw new IllegalArgumentException("Account unsupported");
    }
}
