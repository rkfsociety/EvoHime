package com.evohime.android;

/** Presentation-only conditions for the existing scrollable chat. */
final class ChatSurfacePresentation {
    static final int MAX_CHAT_WIDTH_DP=720;
    private ChatSurfacePresentation(){}
    static boolean stackModelOptions(int availableDp,float fontScale){
        return availableDp<330||availableDp<440&&fontScale>=1.3f;
    }
    // The companion occupies its own measured row; the input always retains the full width.
    // Shrinking or removing the row for the keyboard and short windows protects the transcript.
    static int companionSize(int widthDp,int heightDp,int preferenceDp,boolean empty,boolean ime,boolean enabled){
        if(!enabled||ime||widthDp<280)return 0;
        int preference=Math.max(44,Math.min(84,preferenceDp));
        if(empty){
            if(heightDp<400)return 0;
            return Math.min(Math.min(Math.round(preference*2.15f),heightDp/3),widthDp/2);
        }
        if(heightDp<520)return 0;
        return Math.min(widthDp<600?48:68,Math.round(preference*1.12f));
    }
    static boolean showActivityBubble(boolean inChat,boolean active,boolean sameChat){
        return inChat&&active&&sameChat;
    }
    static boolean showCompanionStage(boolean inChat,boolean avatarVisible,boolean activityVisible){
        return inChat&&(avatarVisible||activityVisible);
    }
    static int journalMaxHeightDp(int availableDp){
        return Math.max(48,Math.min(240,availableDp/3));
    }
    static int visibleActivityRows(boolean expanded){
        return expanded?3:1;
    }
    // ChatUsageText provides the full, labelled usage report. Keep request count,
    // total tokens and a non-zero reported cost in the collapsed strip.
    static String compactUsage(String usage){
        if(usage.isEmpty())return "";
        String[] lines=usage.split("\n");
        if(lines.length<2)return usage;
        String compact=lines[0]+" · "+lines[1];
        for(String line:lines)if(line.startsWith("≈ $"))return compact+"\n"+line;
        return compact;
    }
    static boolean showJump(boolean menuOpen,int remainingPixels,int thresholdPixels){
        return !menuOpen&&remainingPixels>Math.max(0,thresholdPixels);
    }
}
