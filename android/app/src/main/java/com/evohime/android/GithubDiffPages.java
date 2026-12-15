package com.evohime.android;

import java.util.ArrayList;
import java.util.List;

/** Bounded display pages preserve every character and the original diff spans. */
final class GithubDiffPages {
    private static final int MAX_LINES=60, MAX_CHARS=12000;
    static List<Integer> boundaries(CharSequence text){
        List<Integer> result=new ArrayList<>();
        result.add(0);
        int start=0,lines=0;
        for(int i=0;i<text.length();i++){
            if(text.charAt(i)=='\n')lines++;
            int end=i+1;
            if(end<text.length()&&(lines>=MAX_LINES||end-start>=MAX_CHARS)){
                if(Character.isHighSurrogate(text.charAt(i))&&Character.isLowSurrogate(text.charAt(end)))continue;
                result.add(end);start=end;lines=0;
            }
        }
        result.add(text.length());return result;
    }
}
