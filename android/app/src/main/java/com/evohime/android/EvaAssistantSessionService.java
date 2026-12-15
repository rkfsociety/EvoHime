package com.evohime.android;

import android.os.Bundle;
import android.service.voice.VoiceInteractionSession;
import android.service.voice.VoiceInteractionSessionService;

/** Creates the transient voice UI separately from the always-on assistant service. */
public final class EvaAssistantSessionService extends VoiceInteractionSessionService {
    @Override public VoiceInteractionSession onNewSession(Bundle args) {
        return new EvaAssistantSession(this);
    }
}
