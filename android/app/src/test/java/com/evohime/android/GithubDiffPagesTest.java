package com.evohime.android;

import org.junit.Test;
import java.util.List;
import static org.junit.Assert.*;

public class GithubDiffPagesTest {
    @Test public void pagesPreserveAllDiffContent(){
        StringBuilder text=new StringBuilder();
        for(int i=0;i<143;i++)text.append("+ ").append(i).append("\n");
        List<Integer> edges=GithubDiffPages.boundaries(text);
        assertEquals(4,edges.size());
        StringBuilder restored=new StringBuilder();
        for(int i=1;i<edges.size();i++)restored.append(text.subSequence(edges.get(i-1),edges.get(i)));
        assertEquals(text.toString(),restored.toString());
    }
    @Test public void emptyAndLongLinesRemainSafe(){
        assertEquals(java.util.Arrays.asList(0,0),GithubDiffPages.boundaries(""));
        StringBuilder s=new StringBuilder();for(int i=0;i<11999;i++)s.append("a");s.append("😀tail");
        List<Integer> edges=GithubDiffPages.boundaries(s);
        assertEquals(Integer.valueOf(12001),edges.get(1));
        assertEquals(Integer.valueOf(s.length()),edges.get(edges.size()-1));
    }
}
