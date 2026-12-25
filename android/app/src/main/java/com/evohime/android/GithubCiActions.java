package com.evohime.android;

import java.util.Locale;
import java.util.function.Consumer;
import java.util.function.Predicate;

/** Each publication card has independent, persistent one-shot user actions. */
final class GithubCiActions {
    private final String key;
    private final Predicate<String> consumed;
    private final Consumer<String> consume;

    GithubCiActions(String key,Predicate<String> consumed,Consumer<String> consume){
        this.key=key;this.consumed=consumed;this.consume=consume;
    }
    static String key(String chat,String repository,String branch,String sha,String turn){
        return part(chat)+part(repository.toLowerCase(Locale.ROOT))+part(branch)+part(sha.toLowerCase(Locale.ROOT))+part(turn);
    }
    private static String part(String value){return value.length()+":"+value;}
    boolean canCheck(){return !consumed.test("check:"+key)&&canDiagnose();}
    boolean canDiagnose(){return !consumed.test("diagnosis:"+key);}
    void consumeCheck(){consume.accept("check:"+key);}
    // The old card is no longer actionable once a repair turn is accepted.
    void consumeDiagnosis(){consume.accept("diagnosis:"+key);}
}
