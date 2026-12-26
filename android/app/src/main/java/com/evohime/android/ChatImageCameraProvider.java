package com.evohime.android;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.util.ArrayList;
import java.util.UUID;

/** Temporary, single-file URI grant for a user-initiated external camera capture. */
public final class ChatImageCameraProvider extends ContentProvider {
    private static final String DIRECTORY="chat-camera-capture", SUFFIX=".jpg";
    private static final int GRANT=Intent.FLAG_GRANT_READ_URI_PERMISSION|Intent.FLAG_GRANT_WRITE_URI_PERMISSION;
    private static final Object LOCK=new Object();

    static Uri prepare(Context context)throws IOException{
        synchronized(LOCK){
            File directory=new File(context.getCacheDir(),DIRECTORY);
            if(!directory.isDirectory()&&!directory.mkdirs())throw new IOException("Camera cache unavailable");
            pruneAbandoned(context);
            String token=UUID.randomUUID().toString();
            File target=new File(directory,token+SUFFIX);
            if(!target.createNewFile())throw new IOException("Camera cache unavailable");
            return uri(context,token);
        }
    }

    /** Only app-created UUID camera cache files are eligible for cleanup.
     * Call when no restored camera picker or in-process import can still use them. */
    static void pruneAbandoned(Context context)throws IOException{
        synchronized(LOCK){
            File directory=new File(context.getCacheDir(),DIRECTORY);
            if(!directory.isDirectory())return;
            File[] old=directory.listFiles((dir,name)->name.matches("[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\\.jpg"));
            if(old==null)throw new IOException("Camera cache unavailable");
            for(File file:old){
                Uri previous=uri(context,file.getName().substring(0,file.getName().length()-SUFFIX.length()));
                context.revokeUriPermission(previous,GRANT);
                if(file.exists()&&!file.delete())throw new IOException("Camera cache cleanup failed");
            }

        }
    }

    private static Uri uri(Context context,String token){
        return new Uri.Builder().scheme("content").authority(context.getPackageName()+".chat-camera")
            .appendPath(token).build();
    }
    static boolean belongsToApp(Context context,Uri uri){
        return context!=null&&uri!=null&&"content".equals(uri.getScheme())
            &&(context.getPackageName()+".chat-camera").equals(uri.getAuthority())
            &&uri.getPathSegments().size()==1&&uri.getPathSegments().get(0).matches("[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}");
    }
    private static File resolve(Context context,Uri uri){
        if(!belongsToApp(context,uri))throw new IllegalArgumentException("Invalid camera URI");
        return new File(new File(context.getCacheDir(),DIRECTORY),uri.getPathSegments().get(0)+SUFFIX);
    }
    static void revoke(Context context,Uri uri){
        if(belongsToApp(context,uri))context.revokeUriPermission(uri,GRANT);
    }
    static void cleanup(Context context,Uri uri){
        if(!belongsToApp(context,uri))return;
        synchronized(LOCK){revoke(context,uri);resolve(context,uri).delete();}
    }

    @Override public boolean onCreate(){return true;}
    @Override public String getType(Uri uri){resolve(getContext(),uri);return "image/jpeg";}
    @Override public ParcelFileDescriptor openFile(Uri uri,String mode)throws FileNotFoundException{
        File file=resolve(getContext(),uri);
        if(!file.isFile())throw new FileNotFoundException("Camera target unavailable");
        int flags;
        switch(mode){
            case "r":flags=ParcelFileDescriptor.MODE_READ_ONLY;break;
            case "w":case "wt":flags=ParcelFileDescriptor.MODE_WRITE_ONLY|ParcelFileDescriptor.MODE_TRUNCATE;break;
            case "rw":flags=ParcelFileDescriptor.MODE_READ_WRITE;break;
            case "rwt":flags=ParcelFileDescriptor.MODE_READ_WRITE|ParcelFileDescriptor.MODE_TRUNCATE;break;
            default:throw new FileNotFoundException("Unsupported camera access");
        }
        // No MODE_CREATE: only a previously prepared exact UUID can be opened.
        return ParcelFileDescriptor.open(file,flags);
    }
    @Override public Cursor query(Uri uri,String[] projection,String selection,String[] args,String sortOrder){
        File file=resolve(getContext(),uri);
        String[] columns=projection==null?new String[]{OpenableColumns.DISPLAY_NAME,OpenableColumns.SIZE}:projection;
        MatrixCursor cursor=new MatrixCursor(columns,1);
        if(file.isFile()){
            ArrayList<Object> row=new ArrayList<>(columns.length);
            for(String column:columns){
                if(OpenableColumns.DISPLAY_NAME.equals(column))row.add("Eva-photo.jpg");
                else if(OpenableColumns.SIZE.equals(column))row.add(file.length());
                else row.add(null);
            }
            cursor.addRow(row);
        }
        return cursor;
    }
    @Override public Uri insert(Uri uri,ContentValues values){throw new UnsupportedOperationException();}
    @Override public int update(Uri uri,ContentValues values,String selection,String[] args){throw new UnsupportedOperationException();}
    @Override public int delete(Uri uri,String selection,String[] args){throw new UnsupportedOperationException();}
}
