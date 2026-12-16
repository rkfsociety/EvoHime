package com.evohime.android;

import android.content.*;
import android.content.pm.PackageInstaller;
import android.widget.Toast;

public final class InstallResultReceiver extends BroadcastReceiver {
    @Override public void onReceive(Context context,Intent intent){
        SharedPreferences prefs=context.getSharedPreferences("android_updates",Context.MODE_PRIVATE);
        int expected=prefs.getInt(UpdateInstallState.SESSION_KEY,-1);
        int callback=intent.getIntExtra(UpdateInstallState.CALLBACK_SESSION,-1);
        int reported=intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID,callback);
        if(!UpdateInstallState.matches(expected,callback,reported))return;
        int status=intent.getIntExtra(PackageInstaller.EXTRA_STATUS,PackageInstaller.STATUS_FAILURE);
        prefs.edit().putInt("install_result",status).apply();
        if(status==PackageInstaller.STATUS_PENDING_USER_ACTION){
            Intent confirm=intent.getParcelableExtra(Intent.EXTRA_INTENT);
            try{
                if(confirm==null)throw new IllegalStateException("Missing confirmation");
                confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);context.startActivity(confirm);
            }catch(RuntimeException e){
                try{context.getPackageManager().getPackageInstaller().abandonSession(expected);}catch(RuntimeException ignored){}
                prefs.edit().putInt("install_result",PackageInstaller.STATUS_FAILURE).apply();
            }
        }else if(status==PackageInstaller.STATUS_SUCCESS){
            // The new app records the installed version on launch. Do not remove unrelated cached APKs.
            try{
                AndroidUpdate metadata=AndroidUpdate.fromCacheRecord(prefs.getString("cached_metadata",""));
                java.io.File file=new java.io.File(context.getCacheDir(),metadata.cacheFileName());
                file.delete();
            }catch(java.io.IOException ignored){}
        }else{
            Toast.makeText(context,UpdateInstallState.resultMessage(status),Toast.LENGTH_LONG).show();
        }
    }
}
