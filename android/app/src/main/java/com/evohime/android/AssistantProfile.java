package com.evohime.android;

import android.content.Context;
import android.content.SharedPreferences;

/** Optional independent inference profile; credentials remain in ProviderSecret. */
final class AssistantProfile {
    static final String PROVIDER="assistant_provider", MODEL="assistant_model",
        EFFORT="assistant_effort", LANGUAGE="assistant_language", QUICK="assistant_quick_answer",
        PUBLIC_SEARCH="assistant_public_search";
    final RouterProvider provider;
    final String model;
    final ChatEffort effort;
    final boolean independent;

    private AssistantProfile(RouterProvider provider,String model,ChatEffort effort,boolean independent){
        this.provider=provider;this.model=model;this.effort=effort;this.independent=independent;
    }

    static AssistantProfile resolve(String ownProvider,String ownModel,String ownEffort,
            RouterProvider globalProvider,String globalModel,ChatEffort globalEffort){
        for(RouterProvider route:RouterProvider.values()){
            if(route.id.equals(ownProvider))
                return new AssistantProfile(route,ownModel==null?"":ownModel.trim(),ChatEffort.fromId(ownEffort),true);
        }
        // A nonempty unknown independent profile must not silently use
        // another vendor's selected account. Keep a display fallback only.
        if(ownProvider!=null&&!ownProvider.isEmpty())
            return new AssistantProfile(globalProvider,"",globalEffort,true);
        return new AssistantProfile(globalProvider,globalModel==null?"":globalModel.trim(),globalEffort,false);
    }

    static SharedPreferences preferences(Context context){
        return context.getApplicationContext().getSharedPreferences("MainActivity",Context.MODE_PRIVATE);
    }

    static AssistantProfile read(Context context){
        SharedPreferences p=preferences(context);
        String stored=p.getString("active_provider","literouter");
        RouterProvider global=RouterProvider.fromId(stored);
        String model=global.id.equals(stored)?p.getString(global.modelPref(),""):"";
        return resolve(p.getString(PROVIDER,""),p.getString(MODEL,""),p.getString(EFFORT,"auto"),
            global,model,ChatEffort.fromId(p.getString("chat_reasoning_effort","auto")));
    }

    /** Fast mode disables developer utilities, not independently authorized public search. */
    static boolean useDeveloperTools(boolean quick){return !quick;}

    static String recognitionLanguage(Context context){
        String tag=preferences(context).getString(LANGUAGE,"");
        return validLanguage(tag)?tag:"";
    }

    static boolean validLanguage(String tag){
        return "".equals(tag)||"ru-RU".equals(tag)||"en-US".equals(tag)||"de-DE".equals(tag);
    }

    String description(){
        return provider.title+" · "+(model.isEmpty()?"модель не выбрана":model);
    }
}
