package com.evohime.android;

import java.util.ArrayList;
import java.util.List;

final class ModelTierFilter {
    enum Tier { FREE, PAID }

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
