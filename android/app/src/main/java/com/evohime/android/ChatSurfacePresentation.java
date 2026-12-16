package com.evohime.android;

/** Presentation-only conditions for the existing scrollable chat. */
final class ChatSurfacePresentation {
    private ChatSurfacePresentation(){}
    static boolean showJump(boolean menuOpen,int remainingPixels,int thresholdPixels){
        return !menuOpen&&remainingPixels>Math.max(0,thresholdPixels);
    }
}
