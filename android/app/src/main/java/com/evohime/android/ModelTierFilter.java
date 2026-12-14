package com.evohime.android;

import java.util.ArrayList;
import java.util.List;

final class ModelTierFilter {
    enum Tier { FREE, PAID }
    enum MenuTier { FREE, PAID, ALL }

    /** Do not repeat the active price filter on every model row. */
    static String menuDetail(boolean free,MenuTier tier){
        return tier==MenuTier.ALL?(free?"Бесплатная":"Платная"):"";
    }

    /** Search the current provider catalog without rewriting model identifiers. */
    static List<String> search(List<String> models,RouterProvider provider,java.util.Set<String> free,
                               MenuTier tier,String query) {
        String normalized=query.trim().toLowerCase(java.util.Locale.ROOT);
        ArrayList<String> result=new ArrayList<>();
        for(String id:models) {
            if(id==null)continue;
            boolean isFree=provider.isFree(id,free);
            if((tier==MenuTier.FREE&&!isFree)||(tier==MenuTier.PAID&&isFree))continue;
            if(id.toLowerCase(java.util.Locale.ROOT).contains(normalized))result.add(id);
        }
        return result;
    }

    static boolean isFree(String modelId) {
        return modelId != null && modelId.endsWith(":free");
    }

    static List<String> filter(List<String> models, Tier tier) {
        ArrayList<String> filtered = new ArrayList<>();
        for (String model : models) {
            if (model != null && isFree(model) == (tier == Tier.FREE)) filtered.add(model);
        }
        return filtered;
    }

    private ModelTierFilter() {}
}
