package com.evohime.android;
import android.content.*;
import android.content.pm.PackageInstaller;
import android.widget.Toast;
public final class InstallResultReceiver extends BroadcastReceiver {
    @Override public void onReceive(Context context, Intent intent) {
        int status=intent.getIntExtra(PackageInstaller.EXTRA_STATUS,PackageInstaller.STATUS_FAILURE);
        context.getSharedPreferences("android_updates",Context.MODE_PRIVATE).edit().putInt("install_result",status).apply();
        if(status==PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent confirm=intent.getParcelableExtra(Intent.EXTRA_INTENT);
            try{
                if(confirm==null)throw new IllegalStateException("Missing confirmation");
                confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);context.startActivity(confirm);
            }catch(RuntimeException e){context.getSharedPreferences("android_updates",Context.MODE_PRIVATE).edit().putInt("install_result",PackageInstaller.STATUS_FAILURE).apply();}
        } else if(status==PackageInstaller.STATUS_SUCCESS) {
            java.io.File[] files=context.getCacheDir().listFiles((dir,name)->name.startsWith("verified-")&&name.endsWith(".apk"));
            if(files!=null)for(java.io.File file:files)file.delete();
        } else {
            Toast.makeText(context,"Установка не завершена: "+intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE),Toast.LENGTH_LONG).show();
        }
    }
}
