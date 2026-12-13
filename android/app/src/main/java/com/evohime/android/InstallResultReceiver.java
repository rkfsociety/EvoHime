package com.evohime.android;
import android.content.*;
import android.content.pm.PackageInstaller;
import android.widget.Toast;
public final class InstallResultReceiver extends BroadcastReceiver {
    @Override public void onReceive(Context context, Intent intent) {
        int status=intent.getIntExtra(PackageInstaller.EXTRA_STATUS,PackageInstaller.STATUS_FAILURE);
        if(status==PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent confirm=intent.getParcelableExtra(Intent.EXTRA_INTENT);
            if(confirm!=null) { confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK); context.startActivity(confirm); }
        } else if(status==PackageInstaller.STATUS_SUCCESS) {
            new java.io.File(context.getCacheDir(),"update.apk").delete();
        } else {
            Toast.makeText(context,"Установка не завершена: "+intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE),Toast.LENGTH_LONG).show();
        }
    }
}
