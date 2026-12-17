package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public final class AssistantDeviceCommandTest {
    @Test public void acceptsBoundedTimersAndCompoundDurations(){
        assertTimer("Поставь таймер на 5 минут",300);
        assertTimer("Ева, пожалуйста, запусти таймер на пять минут",300);
        assertTimer("Таймер на 1 час 30 минут 10 секунд",5410);
        assertTimer("Таймер на двадцать пять секунд",25);
        assertTimer("Таймер на 24 часа",86400);
        for(String invalid:new String[]{"Таймер на 25 часов","Таймер на ноль секунд",
                "Таймер на 2 минуты 1 час","Таймер на -5 минут","Таймер на 1,5 минуты",
                "Таймер на 5 минут и позвони мне","Таймер на 5 минут 2 минуты"})
            assertEquals(invalid,AssistantDeviceCommand.Kind.INVALID,AssistantDeviceCommand.parse(invalid).kind);
    }
    private void assertTimer(String text,int seconds){
        AssistantDeviceCommand command=AssistantDeviceCommand.parse(text);
        assertNotNull(text,command);
        assertEquals(AssistantDeviceCommand.Kind.TIMER,command.kind);
        assertEquals(seconds,command.value);
    }
    @Test public void alarmsRequireValidLocalTime(){
        AssistantDeviceCommand alarm=AssistantDeviceCommand.parse("Поставь будильник на 07:30");
        assertEquals(AssistantDeviceCommand.Kind.ALARM,alarm.kind);
        assertEquals(7,alarm.value);assertEquals(30,alarm.minute);
        alarm=AssistantDeviceCommand.parse("Будильник на двадцать три пятьдесят девять");
        assertEquals(23,alarm.value);assertEquals(59,alarm.minute);
        assertEquals(AssistantDeviceCommand.Kind.INVALID,AssistantDeviceCommand.parse("Будильник на 24:00").kind);
        assertEquals(AssistantDeviceCommand.Kind.INVALID,AssistantDeviceCommand.parse("Будильник на 7:60").kind);
        assertEquals(AssistantDeviceCommand.Kind.INVALID,AssistantDeviceCommand.parse("Будильник на двадцать пять").kind);
    }
    @Test public void volumeAndTorchRequireDirectCommands(){
        assertEquals(1,AssistantDeviceCommand.parse("Ева включи фонарик").value);
        assertEquals(0,AssistantDeviceCommand.parse("Выключи фонарик").value);
        assertEquals(50,AssistantDeviceCommand.parse("Сделай громкость пятьдесят процентов").value);
        assertEquals(100,AssistantDeviceCommand.parse("Установи громкость 100%").value);
        assertEquals(-1,AssistantDeviceCommand.parse("Сделай тише").value);
        assertEquals(AssistantDeviceCommand.Kind.INVALID,AssistantDeviceCommand.parse("Сделай громкость 101%").kind);
        assertEquals(AssistantDeviceCommand.Kind.INVALID,AssistantDeviceCommand.parse("Сделай громкость -50%").kind);
        assertNull(AssistantDeviceCommand.parse("Как включить фонарик?"));
        assertNull(AssistantDeviceCommand.parse("Расскажи, как поставить таймер"));
        assertNull(AssistantDeviceCommand.parse("Ева, не включай фонарик"));
    }
}
