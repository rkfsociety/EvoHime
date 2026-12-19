package com.evohime.android;

/** Presentation-only conditions for the existing scrollable chat. */
final class ChatSurfacePresentation {
    static final int MAX_CHAT_WIDTH_DP=720;
    private ChatSurfacePresentation(){}
    static boolean stackModelOptions(int availableDp,float fontScale){
        return availableDp<330||availableDp<440&&fontScale>=1.3f;
    }
    static int visibleActivityRows(boolean expanded){
        return expanded?3:1;
    }
    // ChatUsageText provides the full, labelled usage report. Keep request count,
    // total tokens and price (including uncertainty) in the collapsed strip.
    static String compactUsage(String usage){
        if(usage.isEmpty())return "";
        String[] lines=usage.split("\n");
        if(lines.length<3)return usage;
        return lines[0]+" · "+lines[1]+"\n"+lines[lines.length-1];
    }
    static boolean showJump(boolean menuOpen,int remainingPixels,int thresholdPixels){
        return !menuOpen&&remainingPixels>Math.max(0,thresholdPixels);
    }
}
