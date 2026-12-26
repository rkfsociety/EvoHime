package com.evohime.android;

import android.content.ContentResolver;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Matrix;
import android.media.ExifInterface;
import android.net.Uri;
import android.util.AtomicFile;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.Locale;

/** Private, bounded normalized JPEG storage. Never stores original URI or EXIF metadata. */
final class ChatImageDrafts {
    static final int MAX_BYTES=2*1024*1024, MAX_DIMENSION=2048;
    private static final long MAX_INPUT_BYTES=12L*1024*1024, MAX_INPUT_PIXELS=100_000_000L;
    private static final int MAX_IMAGES=8;
    private static final Object LOCK=new Object();
    private final File directory;
    private final android.content.SharedPreferences imports;
    private static final java.util.Set<String> IMPORTING=new java.util.HashSet<>();

    static final class Image {
        final String digest;
        final byte[] jpeg;
        Image(byte[] bytes){jpeg=bytes;digest=sha256(bytes);}
    }

    ChatImageDrafts(Context context){directory=new File(context.getFilesDir(),"chat-image-drafts");imports=context.getSharedPreferences("chat_image_imports",Context.MODE_PRIVATE);}

    boolean isImporting(String chat){synchronized(LOCK){return IMPORTING.contains(chat);}}
    boolean anyImporting(){synchronized(LOCK){return !IMPORTING.isEmpty();}}
    void beginImport(String chat)throws IOException{
        synchronized(LOCK){
            file(chat,"draft");
            if(IMPORTING.contains(chat)||!imports.edit().putBoolean(chat,true).commit())throw new IOException("Image import unavailable");
            IMPORTING.add(chat);
        }
    }
    void endImport(String chat,boolean saved){synchronized(LOCK){IMPORTING.remove(chat);if(saved)imports.edit().remove(chat).commit();}}

    /** The caller must pass the exact selected content URI; no persistent gallery grant is needed. */
    Image normalize(ContentResolver resolver,Uri uri)throws IOException{
        if(uri==null||!"content".equals(uri.getScheme()))throw new IOException("Invalid image URI");
        byte[] source;
        try(InputStream in=resolver.openInputStream(uri)){
            if(in==null)throw new IOException("Image unavailable");
            source=readBounded(in,(int)MAX_INPUT_BYTES);
        }
        BitmapFactory.Options bounds=new BitmapFactory.Options();bounds.inJustDecodeBounds=true;
        BitmapFactory.decodeByteArray(source,0,source.length,bounds);
        int width=bounds.outWidth,height=bounds.outHeight;
        if(width<=0||height<=0||(long)width*height>MAX_INPUT_PIXELS||Math.max(width,height)>32768)
            throw new IOException("Unsupported image dimensions");
        BitmapFactory.Options options=new BitmapFactory.Options();
        options.inPreferredConfig=Bitmap.Config.ARGB_8888;options.inSampleSize=1;
        while((long)Math.max(width,height)>MAX_DIMENSION*(long)options.inSampleSize)options.inSampleSize*=2;
        Bitmap bitmap=BitmapFactory.decodeByteArray(source,0,source.length,options);
        if(bitmap==null)throw new IOException("Image decode failed");
        try{
            int orientation=ExifInterface.ORIENTATION_NORMAL;
            try(ByteArrayInputStream stream=new ByteArrayInputStream(source)){
                orientation=new ExifInterface(stream).getAttributeInt(ExifInterface.TAG_ORIENTATION,ExifInterface.ORIENTATION_NORMAL);
            }catch(IOException ignored){}
            Matrix matrix=new Matrix();
            switch(orientation){
                case ExifInterface.ORIENTATION_FLIP_HORIZONTAL:matrix.setScale(-1,1);break;
                case ExifInterface.ORIENTATION_ROTATE_180:matrix.setRotate(180);break;
                case ExifInterface.ORIENTATION_FLIP_VERTICAL:matrix.setScale(1,-1);break;
                case ExifInterface.ORIENTATION_TRANSPOSE:matrix.setRotate(90);matrix.postScale(-1,1);break;
                case ExifInterface.ORIENTATION_ROTATE_90:matrix.setRotate(90);break;
                case ExifInterface.ORIENTATION_TRANSVERSE:matrix.setRotate(-90);matrix.postScale(-1,1);break;
                case ExifInterface.ORIENTATION_ROTATE_270:matrix.setRotate(-90);break;
                default:break;
            }
            if(!matrix.isIdentity()){
                Bitmap oriented=Bitmap.createBitmap(bitmap,0,0,bitmap.getWidth(),bitmap.getHeight(),matrix,true);
                if(oriented!=bitmap)bitmap.recycle();bitmap=oriented;
            }
            return normalizeBitmap(bitmap);
        }finally{bitmap.recycle();}
    }

    /** Encodes the selected bitmap, stripping original metadata and bounding output. */
    Image normalizeBitmap(Bitmap bitmap)throws IOException{
        if(bitmap==null||bitmap.isRecycled()||bitmap.getWidth()<=0||bitmap.getHeight()<=0
            ||(long)bitmap.getWidth()*bitmap.getHeight()>MAX_INPUT_PIXELS)throw new IOException("Invalid image");
        Bitmap scaled=bitmap;
        try{
            int max=Math.max(bitmap.getWidth(),bitmap.getHeight());
            if(max>MAX_DIMENSION){
                scaled=Bitmap.createScaledBitmap(bitmap,Math.max(1,(int)((long)bitmap.getWidth()*MAX_DIMENSION/max)),
                    Math.max(1,(int)((long)bitmap.getHeight()*MAX_DIMENSION/max)),true);
            }
            for(int quality:new int[]{85,70,55,40}){
                ByteArrayOutputStream out=new ByteArrayOutputStream();
                if(!scaled.compress(Bitmap.CompressFormat.JPEG,quality,out))throw new IOException("Image encoding failed");
                if(out.size()<=MAX_BYTES)return new Image(out.toByteArray());
            }
            throw new IOException("Normalized image exceeds limit");
        }finally{if(scaled!=bitmap)scaled.recycle();}
    }

    /** One draft per conversation. Draft identity is never a user-controlled file name. */
    Image draft(String chat)throws IOException{
        synchronized(LOCK){
            Image image=read(chat,"draft",null);
            if(image==null&&imports.getBoolean(chat,false)&&!IMPORTING.contains(chat))throw new IOException("Image import interrupted");
            return image;
        }
    }
    void saveDraft(String chat,Image image)throws IOException{write(chat,"draft",image);}
    void clearDraft(String chat)throws IOException{
        synchronized(LOCK){if(IMPORTING.contains(chat))throw new IOException("Image import active");remove(chat,"draft");if(!imports.edit().remove(chat).commit())throw new IOException("Image import marker unavailable");}
    }

    /** Assigns the selected bytes to the exact queue turn and expected digest. */
    void stageTurn(String chat,String turn,String digest)throws IOException{
        if(!validDigest(digest))throw new IOException("Invalid image binding");
        Image image=read(chat,"draft",digest);if(image==null)throw new IOException("Image draft missing");
        write(chat,turn,image);
    }

    Image readTurn(String chat,String turn,String digest)throws IOException{if(!validDigest(digest))throw new IOException("Invalid image binding");return read(chat,turn,digest);}
    void removeTurn(String chat,String turn)throws IOException{remove(chat,turn);}

    // Unverified references are never accepted as a draft or a retry.
    private File file(String chat,String slot)throws IOException{
        if(chat==null||chat.isEmpty()||chat.length()>128||slot==null
            ||(!slot.equals("draft")&&!slot.matches("[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")))
            throw new IOException("Invalid image scope");
        return new File(directory,sha256(chat.getBytes(java.nio.charset.StandardCharsets.UTF_8))+"-"+slot+".jpg");
    }
    private Image read(String chat,String slot,String digest)throws IOException{
        synchronized(LOCK){
            AtomicFile f=new AtomicFile(file(chat,slot));
            if(!f.getBaseFile().isFile())return null;
            byte[] data;
            try(InputStream in=f.openRead()){data=readBounded(in,MAX_BYTES);}
            Image image=new Image(data);
            if(!validJpeg(data)||(digest!=null&&!digest.equals(image.digest)))throw new IOException("Image missing or changed");
            return image;
        }
    }
    private void write(String chat,String slot,Image image)throws IOException{
        synchronized(LOCK){
            if(image==null||!validJpeg(image.jpeg)||!image.digest.equals(sha256(image.jpeg)))throw new IOException("Invalid image");
            if(!directory.isDirectory()&&!directory.mkdirs())throw new IOException("Image storage unavailable");
            File target=file(chat,slot);File[] files=directory.listFiles((dir,name)->name.matches("[0-9a-f]{64}-(draft|[0-9a-f-]{36})\\.jpg(\\.new|\\.bak)?"));
            if(files==null||(!target.exists()&&files.length>=MAX_IMAGES))throw new IOException("Image storage is full; remove unused images");
            AtomicFile f=new AtomicFile(target);FileOutputStream stream=f.startWrite();
            try{stream.write(image.jpeg);f.finishWrite(stream);}catch(IOException|RuntimeException error){f.failWrite(stream);throw error;}
        }
    }
    private void remove(String chat,String slot)throws IOException{
        synchronized(LOCK){new AtomicFile(file(chat,slot)).delete();}
    }
    /** Cleans only well-formed turn files belonging to this chat and absent from its pending queue.
     * Caller must establish that no live task can still use the chat's staged file. */
    void reconcileChat(String chat,java.util.Collection<String> pendingTurns)throws IOException{
        removeUnreferenced(chat,new java.util.HashSet<>(pendingTurns),false);
    }
    void clearChat(String chat)throws IOException{
        synchronized(LOCK){if(IMPORTING.contains(chat))throw new IOException("Image import active");removeUnreferenced(chat,java.util.Collections.emptySet(),true);imports.edit().remove(chat).commit();}
    }
    private void removeUnreferenced(String chat,java.util.Set<String> retained,boolean includeDraft)throws IOException{
        synchronized(LOCK){
            if(chat==null||chat.isEmpty()||chat.length()>128)throw new IOException("Invalid image scope");
            String prefix=sha256(chat.getBytes(java.nio.charset.StandardCharsets.UTF_8))+"-";
            File[] files=directory.listFiles((dir,name)->name.startsWith(prefix));
            if(files==null)return;
            for(File candidate:files){
                String suffix=candidate.getName().substring(prefix.length());
                int dot=suffix.indexOf('.');
                if(dot<0)continue;
                String slot=suffix.substring(0,dot),extension=suffix.substring(dot);
                if(!extension.equals(".jpg")&&!extension.equals(".jpg.new")&&!extension.equals(".jpg.bak"))continue;
                if(slot.equals("draft")&&!includeDraft)continue;
                if(!slot.equals("draft")&&!slot.matches("[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"))continue;
                if(!retained.contains(slot))new AtomicFile(file(chat,slot)).delete();
            }
        }
    }
    static boolean validDigest(String digest){return digest!=null&&digest.matches("[0-9a-f]{64}");}
    static boolean validJpeg(byte[] data){
        return data!=null&&data.length>=4&&data.length<=MAX_BYTES&&(data[0]&255)==255&&(data[1]&255)==216
            &&(data[data.length-2]&255)==255&&(data[data.length-1]&255)==217;
    }
    static byte[] readBounded(InputStream input,int limit)throws IOException{
        ByteArrayOutputStream out=new ByteArrayOutputStream();byte[] buffer=new byte[8192];
        for(int count;(count=input.read(buffer))!=-1;){
            if(count==0)throw new IOException("Image stream stalled");
            if(count>limit-out.size())throw new IOException("Image exceeds limit");
            out.write(buffer,0,count);
        }
        return out.toByteArray();
    }
    static String sha256(byte[] bytes){
        try{
            byte[] digest=MessageDigest.getInstance("SHA-256").digest(bytes);
            StringBuilder result=new StringBuilder(64);
            for(byte b:digest)result.append(String.format(Locale.ROOT,"%02x",b&255));
            return result.toString();
        }catch(NoSuchAlgorithmException impossible){throw new IllegalStateException(impossible);}
    }
}
