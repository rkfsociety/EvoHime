package com.evohime.android;

import java.util.HashMap;
import java.util.Map;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Bounded grammar for explicit Android-only commands. No model/tool output enters it. */
final class AssistantDeviceCommand {
    enum Kind { TIMER, ALARM, TORCH, VOLUME, VOLUME_STEP, INVALID }
    final Kind kind;
    final int value, minute;
    final String message;
    private AssistantDeviceCommand(Kind kind,int value,int minute,String message){
        this.kind=kind;this.value=value;this.minute=minute;this.message=message;
    }
    private static AssistantDeviceCommand of(Kind kind,int value,int minute){
        return new AssistantDeviceCommand(kind,value,minute,"");
    }
    private static AssistantDeviceCommand invalid(String message){
        return new AssistantDeviceCommand(Kind.INVALID,0,0,message);
    }
    private static final Map<String,Integer> NUMBERS=new HashMap<>();
    static {
        String[] small={"ноль","один","два","три","четыре","пять","шесть","семь","восемь","девять",
            "десять","одиннадцать","двенадцать","тринадцать","четырнадцать","пятнадцать",
            "шестнадцать","семнадцать","восемнадцать","девятнадцать"};
        for(int i=0;i<small.length;i++)NUMBERS.put(small[i],i);
        NUMBERS.put("одна",1);NUMBERS.put("одно",1);NUMBERS.put("две",2);
        String[] tens={"двадцать","тридцать","сорок","пятьдесят","шестьдесят","семьдесят","восемьдесят","девяносто"};
        for(int i=0;i<tens.length;i++)NUMBERS.put(tens[i],20+i*10);
        NUMBERS.put("сто",100);
    }
    static int number(String value){
        String text=value.trim();
        if(text.matches("[0-9]{1,6}"))return Integer.parseInt(text);
        Integer direct=NUMBERS.get(text);
        if(direct!=null)return direct;
        String[] words=text.split(" ");
        if(words.length==2){
            Integer a=NUMBERS.get(words[0]),b=NUMBERS.get(words[1]);
            if(a!=null&&b!=null&&a>=20&&a<=90&&a%10==0&&b>=1&&b<=9)return a+b;
        }
        return -1;
    }
    private static final Pattern TIMER_PART=Pattern.compile("([0-9а-я ]+?) (час|часа|часов|минуту|минута|минуты|минут|секунду|секунда|секунды|секунд)(?: |$)");
    private static int duration(String text){
        Matcher matcher=TIMER_PART.matcher(text);
        int position=0,lastUnit=86400;
        long total=0;
        while(matcher.find()){
            if(matcher.start()!=position)return -1;
            int n=number(matcher.group(1));
            String unit=matcher.group(2);
            int seconds=unit.startsWith("час")?3600:unit.startsWith("минут")?60:1;
            if(n<0||seconds>=lastUnit)return -1;
            total+=(long)n*seconds;
            if(total>86400)return -1;
            lastUnit=seconds;position=matcher.end();
        }
        return position==text.length()&&total>0?(int)total:-1;
    }
    private static final Pattern ALARM_NUMERIC=Pattern.compile("([0-9]{1,2})(?: ([0-9]{1,2}))?");
    private static int[] alarmTime(String text){
        Matcher numeric=ALARM_NUMERIC.matcher(text);
        if(numeric.matches())return validTime(Integer.parseInt(numeric.group(1)),
            numeric.group(2)==null?0:Integer.parseInt(numeric.group(2)));
        // A spoken full hour is accepted, otherwise split at word boundaries.
        int hour=number(text);
        if(hour>=0)return validTime(hour,0);
        int[] found=null;
        for(int i=text.indexOf(' ');i>=0;i=text.indexOf(' ',i+1)){
            int[] candidate=validTime(number(text.substring(0,i)),number(text.substring(i+1)));
            if(candidate!=null){
                if(found!=null)return null;
                found=candidate;
            }
        }
        return found;
    }
    private static int[] validTime(int hour,int minute){
        return hour>=0&&hour<=23&&minute>=0&&minute<=59?new int[]{hour,minute}:null;
    }

    static AssistantDeviceCommand parse(String spoken){
        String raw=AssistantPrompt.normalize(spoken);
        String text=AssistantPhoneActions.normalizedLabel(raw);
        if(text.startsWith("ева ")||text.startsWith("эва "))text=text.substring(4);
        if(text.startsWith("пожалуйста "))text=text.substring(11);
        switch(text){
            case "включи фонарик":case "включить фонарик":return of(Kind.TORCH,1,0);
            case "выключи фонарик":case "выключить фонарик":return of(Kind.TORCH,0,0);
            case "громче":case "сделай громче":case "увеличь громкость":return of(Kind.VOLUME_STEP,1,0);
            case "тише":case "сделай тише":case "уменьши громкость":return of(Kind.VOLUME_STEP,-1,0);
        }
        boolean signed=Pattern.compile("[+−-]\\s*[0-9]").matcher(raw).find();
        boolean fractional=Pattern.compile("[0-9][.,][0-9]").matcher(raw).find();
        Matcher timer=Pattern.compile("(?:(?:поставь|установи|запусти|включи) )?таймер(?: на)?(?: (.*))?").matcher(text);
        if(timer.matches()){
            int seconds=timer.group(1)==null||signed||fractional?-1:duration(timer.group(1));
            return seconds>0?of(Kind.TIMER,seconds,0):invalid("Укажите длительность от секунды до 24 часов, например: таймер на 5 минут.");
        }
        Matcher alarm=Pattern.compile("(?:(?:поставь|установи|заведи) )?будильник(?: на)?(?: (.*))?").matcher(text);
        if(alarm.matches()){
            int[] time=alarm.group(1)==null||signed||fractional?null:alarmTime(alarm.group(1));
            return time==null?invalid("Укажите время будильника, например: 7:30."):of(Kind.ALARM,time[0],time[1]);
        }
        Matcher volume=Pattern.compile("(?:установи|поставь|сделай) громкость(?: на)?(?: (.*))?").matcher(text);
        if(volume.matches()){
            String value=volume.group(1);
            int percent=value==null||signed||fractional?-1:number(value.replaceFirst(" (процент|процента|процентов)$",""));
            return percent>=0&&percent<=100?of(Kind.VOLUME,percent,0):invalid("Укажите громкость от 0 до 100 процентов.");
        }
        return null;
    }
}
