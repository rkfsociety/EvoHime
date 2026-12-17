package com.evohime.android;

import android.app.KeyguardManager;
import android.Manifest;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraManager;
import android.media.AudioManager;
import android.provider.AlarmClock;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.provider.MediaStore;
import android.provider.Settings;
import java.util.Locale;
import org.json.JSONObject;

/** Explicitly spoken commands only; never accepts model-generated intents. */
final class AssistantPhoneActions {
    static final class Result {
        final Intent intent;
        final String message;
        final boolean completed;
        Result(Intent intent,String message){this(intent,message,false);}
        Result(Intent intent,String message,boolean completed){this.intent=intent;this.message=message;this.completed=completed;}
    }
    private AssistantPhoneActions(){}

    static String commandInput(String spoken){
        String text=AssistantPrompt.normalize(spoken);
        String normalized=normalizedLabel(text);
        if(normalized.startsWith("ева ")||normalized.startsWith("эва "))return text;
        if(normalized.startsWith("открой ")||normalized.startsWith("открои ")
                ||normalized.startsWith("открыть ")||normalized.startsWith("запусти ")
                ||normalized.startsWith("запустить "))return "Ева "+text;
        return "";
    }
    static String normalizedLabel(String value){
        return value==null?"":value.toLowerCase(Locale.ROOT).replace('ё','е')
            .replaceAll("[^\\p{L}\\p{N}]+"," ").trim();
    }
    static String systemAction(String target){
        switch(target){
            case "настройки":case "settings":return Settings.ACTION_SETTINGS;
            case "wi fi":case "вай фай":case "вайфай":case "wifi":
            case "настройки wi fi":case "настройки wifi":return Settings.ACTION_WIFI_SETTINGS;
            case "bluetooth":case "блютуз":case "блютус":
            case "настройки bluetooth":return Settings.ACTION_BLUETOOTH_SETTINGS;
            case "экран":case "настройки экрана":return Settings.ACTION_DISPLAY_SETTINGS;
            case "звук":case "настройки звука":return Settings.ACTION_SOUND_SETTINGS;
            case "камера":case "камеру":case "camera":return MediaStore.INTENT_ACTION_STILL_IMAGE_CAMERA;
            default:return "";
        }
    }

    private static Result executeDevice(Context context,AssistantDeviceCommand command){
        if(command.kind==AssistantDeviceCommand.Kind.INVALID)return new Result(null,command.message);
        KeyguardManager lock=context.getSystemService(KeyguardManager.class);
        if(lock!=null&&lock.isDeviceLocked())return new Result(null,"Сначала разблокируйте телефон.");
        try{
            switch(command.kind){
                case TIMER:
                    return new Result(new Intent(AlarmClock.ACTION_SET_TIMER)
                        .putExtra(AlarmClock.EXTRA_LENGTH,command.value)
                        .putExtra(AlarmClock.EXTRA_SKIP_UI,false),"Открываю таймер в приложении часов.");
                case ALARM:
                    return new Result(new Intent(AlarmClock.ACTION_SET_ALARM)
                        .putExtra(AlarmClock.EXTRA_HOUR,command.value)
                        .putExtra(AlarmClock.EXTRA_MINUTES,command.minute)
                        .putExtra(AlarmClock.EXTRA_SKIP_UI,false),"Открываю будильник в приложении часов.");
                case TORCH:
                    if(context.checkSelfPermission(Manifest.permission.CAMERA)!=PackageManager.PERMISSION_GRANTED)
                        return new Result(null,"Разрешите управление фонариком в настройках помощника.");
                    CameraManager cameras=context.getSystemService(CameraManager.class);
                    if(cameras==null)return new Result(null,"Фонарик недоступен.");
                    for(String id:cameras.getCameraIdList()){
                        CameraCharacteristics info=cameras.getCameraCharacteristics(id);
                        if(Boolean.TRUE.equals(info.get(CameraCharacteristics.FLASH_INFO_AVAILABLE))
                                &&Integer.valueOf(CameraCharacteristics.LENS_FACING_BACK).equals(info.get(CameraCharacteristics.LENS_FACING))){
                            cameras.setTorchMode(id,command.value==1);
                            return new Result(null,command.value==1?"Фонарик включён.":"Фонарик выключен.",true);
                        }
                    }
                    return new Result(null,"На задней камере нет доступного фонарика.");
                case VOLUME:case VOLUME_STEP:
                    AudioManager audio=context.getSystemService(AudioManager.class);
                    if(audio==null||audio.isVolumeFixed())return new Result(null,"Громкость недоступна для изменения.");
                    int stream=AudioManager.STREAM_MUSIC;
                    int min=audio.getStreamMinVolume(stream),max=audio.getStreamMaxVolume(stream);
                    int target=command.kind==AssistantDeviceCommand.Kind.VOLUME?
                        min+Math.round((max-min)*command.value/100f):
                        Math.max(min,Math.min(max,audio.getStreamVolume(stream)+command.value));
                    audio.setStreamVolume(stream,target,AudioManager.FLAG_SHOW_UI);
                    int actual=audio.getStreamVolume(stream);
                    int percent=max==min?0:Math.round((actual-min)*100f/(max-min));
                    return new Result(null,"Громкость мультимедиа: "+percent+"%.",true);
                default:return new Result(null,"Команда недоступна.");
            }
        }catch(CameraAccessException|RuntimeException error){
            return new Result(null,"Не удалось выполнить команду. Проверьте разрешения и состояние устройства.");
        }
    }

    /** Null means regular conversation; a matched command is never sent to the model. */
    static Result resolve(Context context,String spoken){
        AssistantDeviceCommand device=AssistantDeviceCommand.parse(spoken);
        if(device!=null)return executeDevice(context,device);
        String input=commandInput(spoken);
        if(input.isEmpty())return null;
        final JSONObject command;
        try{
            String result=AssistantPrompt.preparedText(NativeBridge.voiceRequest("voice.command_parse",input));
            if(result.isEmpty())return null;
            command=new JSONObject(result);
        }catch(Exception|LinkageError error){return null;}
        if(!command.optBoolean("matched")||!"open_app".equals(command.optString("kind")))return null;
        String target=normalizedLabel(command.optString("target"));
        if(target.isEmpty())return new Result(null,"Уточните название приложения.");
        KeyguardManager lock=context.getSystemService(KeyguardManager.class);
        if(lock!=null&&lock.isDeviceLocked())return new Result(null,"Сначала разблокируйте телефон.");
        String action=systemAction(target);
        if(!action.isEmpty())return new Result(new Intent(action),"Открываю: "+target);
        try{
            PackageManager pm=context.getPackageManager();
            Intent launcher=new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER);
            ComponentName match=null;
            for(ResolveInfo item:pm.queryIntentActivities(launcher,0)){
                if(item.activityInfo==null||!item.activityInfo.exported||!item.activityInfo.enabled
                        ||!item.activityInfo.applicationInfo.enabled)continue;
                if(!target.equals(normalizedLabel(item.loadLabel(pm).toString())))continue;
                ComponentName component=new ComponentName(item.activityInfo.packageName,item.activityInfo.name);
                if(match!=null&&!match.equals(component))
                    return new Result(null,"Найдено несколько приложений. Откройте нужное вручную.");
                match=component;
            }
            if(match!=null)return new Result(launcher.setComponent(match),"Открываю: "+target);
        }catch(RuntimeException error){return new Result(null,"Не удалось проверить установленные приложения.");}
        return new Result(null,"Приложение не найдено. Назовите его так, как оно подписано на телефоне.");
    }
}
