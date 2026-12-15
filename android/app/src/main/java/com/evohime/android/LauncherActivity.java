package com.evohime.android;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;

/** Only exported app entry point; never forwards untrusted intent data to chat. */
public final class LauncherActivity extends Activity {
    @Override protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        Intent open=new Intent(this, MainActivity.class);
        open.setAction(Intent.ACTION_MAIN);
        open.addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP|Intent.FLAG_ACTIVITY_SINGLE_TOP);
        startActivity(open);
        finish();
    }
}
