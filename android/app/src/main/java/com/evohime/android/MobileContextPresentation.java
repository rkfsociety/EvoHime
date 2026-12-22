package com.evohime.android;

import java.util.ArrayList;
import java.util.List;
import java.util.Comparator;
import org.json.JSONObject;

/** Display-only projection of shared Core category estimates and provider usage. */
final class MobileContextPresentation {
    static final String[] KEYS={"terminal","files","reasoning","messages","memory","other_tools","compression","unallocated","tool_catalog","project_agents","system_rules","skills","global_agents","mcp","persistent_other","instructions_tools"};
    static final class Row {
        final String key;
        final long tokens;
        Row(String key,long tokens){this.key=key;this.tokens=tokens;}
    }
    static long current(JSONObject sample){return sample==null?-1:sample.optLong("input_tokens",sample.optLong("estimated_tokens",-1));}
    static boolean actual(JSONObject sample){return sample!=null&&sample.optLong("input_tokens",-1)>=0;}
    static List<Row> rows(JSONObject sample){
        List<Row> result=new ArrayList<>();
        long total=current(sample);
        if(total<0)return result;
        JSONObject raw=sample.optJSONObject("categories");
        List<Row> weights=new ArrayList<>();
        long sum=0;
        if(raw!=null)for(String key:KEYS){
            if("unallocated".equals(key))continue;
            long value=raw.optLong(key,-1);
            // Shared Core counts are bounded; refuse corrupt/unbounded metadata.
            if(value>0&&value<=Integer.MAX_VALUE){weights.add(new Row(key,value));sum+=value;}
        }
        double scale=sum>total?(double)total/sum:1;
        long allocated=0;
        long[] amounts=new long[weights.size()];
        double[] remainder=new double[weights.size()];
        List<Integer> order=new ArrayList<>();
        for(int i=0;i<weights.size();i++){
            double projected=weights.get(i).tokens*scale;
            amounts[i]=(long)Math.floor(projected);
            remainder[i]=projected-amounts[i];allocated+=amounts[i];order.add(i);
        }
        order.sort(Comparator.comparingDouble((Integer i)->-remainder[i]).thenComparingInt(i->i));
        long left=Math.min(total,sum)-allocated;
        for(int i:order){if(left<=0)break;amounts[i]++;left--;}
        allocated=0;
        for(int i=0;i<weights.size();i++){if(amounts[i]>0)result.add(new Row(weights.get(i).key,amounts[i]));allocated+=amounts[i];}
        if(total>allocated)result.add(new Row("unallocated",total-allocated));
        return result;
    }
    static int color(String key){
        switch(key){
            case "files":return 0xff7c95e6;case "terminal":return 0xff55b386;case "reasoning":return 0xff9a8bf0;
            case "messages":return 0xffd3aa55;case "instructions_tools":case "tool_catalog":return 0xff5fa8c7;
            case "memory":return 0xffb483d0;case "compression":return 0xff4ec9a4;case "unallocated":return 0xff687281;
            default:return 0xff8a8a99;
        }
    }
    static String label(String key,boolean en){
        String[] ru={"Терминал","Файлы","Рассуждения","Сообщения","Память","Результаты инструментов","Сжатие","Нераспределено","Каталог инструментов","AGENTS.md проекта","Системные инструкции","Навыки","Глобальный AGENTS.md","Инструкции MCP","Прочие постоянные инструкции","Инструкции (сводная категория)"};
        String[] english={"Terminal","Files","Reasoning","Messages","Memory","Tool results","Compression","Unallocated","Tool catalog","Project AGENTS.md","System instructions","Skills","Global AGENTS.md","MCP instructions","Other persistent instructions","Instructions (combined)"};
        for(int i=0;i<KEYS.length;i++)if(KEYS[i].equals(key))return en?english[i]:ru[i];
        return key;
    }
    private MobileContextPresentation(){}
}
