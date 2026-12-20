package com.evohime.android;

import java.util.Locale;
import java.util.regex.Pattern;

/** Local matching only. Stable enum keys are also used for per-project overrides. */
enum ProjectCover {
    HIVE("Улей",R.drawable.hive_valley,"evohime|evo hime|ева|улей|hive"),
    GAME("Игры",R.drawable.cover_castle,"bdo|бдо|black ?desert|game[a-z]*|gaming|игр[а-я]*|unity|unreal"),
    CAMERA("Камеры",R.drawable.cover_lens,"idmvs|hik[a-z0-9]*|кам[её]р[а-я]*|camera|vision|qr|сканер[а-я]*|маркиров[а-я]*"),
    MOBILE("Мобильные приложения",R.drawable.cover_mobile,"android|mobile|ios|apk|adb|телефон[а-я]*|андроид[а-я]*"),
    SERVER("Серверы",R.drawable.cover_server,"server[s]?|сервер[а-я]*|backend|docker|devops|vps|hosting|api"),
    GEARS("Инженерия",R.drawable.cover_gears,"cad|autocad|3d|cnc|чпу|шестер[а-я]*|механ[а-я]*|стан[оек][а-я]*|производств[а-я]*"),
    VOICE("Звук",R.drawable.cover_studio,"audio|voice|tts|stt|music|голос[а-я]*|музык[а-я]*|звук[а-я]*"),
    AI("Нейросети",R.drawable.cover_brain,"ai|ml|llm|gpt|нейро[а-я]*|ии|агент[а-я]*|assistant|model[s]?"),
    DATA("Аналитика",R.drawable.cover_charts,"data|crm|dashboard|analytics|аналит[а-я]*|отчет[а-я]*|склад[а-я]*|финанс[а-я]*"),
    BOOKS("Документы",R.drawable.cover_books,"doc[s]?|notes|wiki|книг[а-я]*|замет[а-я]*|документ[а-я]*|уч[её]б[а-я]*"),
    WEB("Веб",R.drawable.cover_globe,"web|website|site|сайт[а-я]*|интернет|сеть|vpn|network|frontend"),
    CODE("Разработка",R.drawable.cover_code,"git|github|code|codex|python|rust|java|код|разработ[а-я]*"),
    SPACE("Космос",R.drawable.cover_rover,"space|rover|космо[а-я]*"),
    LAKE("Ночное озеро",R.drawable.night_lake,"личн[а-я]*|personal"),
    CITY("Город",R.drawable.hive_city,"город|city");

    final String title;
    final int resource;
    private final Pattern pattern;
    private static final ProjectCover[] FALLBACK={SPACE,LAKE,CITY,HIVE,WEB,CODE};
    ProjectCover(String title,int resource,String keywords){
        this.title=title;
        this.resource=resource;
        pattern=Pattern.compile("(?:^| )(?:"+keywords+")(?: |$)");
    }
    static ProjectCover resolve(String id,String name,String repository,String override){
        for(ProjectCover cover:values())if(cover.name().equals(override))return cover;
        String repo=repository.substring(repository.lastIndexOf('/')+1);
        for(String source:new String[]{repo,name}){
            String words=source.replaceAll("([a-z])([A-Z])","$1 $2")
                .toLowerCase(Locale.ROOT).replace('ё','е').replaceAll("[^a-zа-я0-9]+"," ");
            for(ProjectCover cover:values())if(cover.pattern.matcher(words).find())return cover;
        }
        return FALLBACK[Math.floorMod(id.hashCode(),FALLBACK.length)];
    }
}
