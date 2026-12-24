package com.evohime.android;

/** Approval choice for a chat. Full mode never grants new tool or account permissions. */
enum ChatWorkMode {
    ASK("С запросами","Подтверждать публикацию изменений",0xff80dfb4,0x331e6651,0x66428b72,0x66539780),
    FULL("Полный доступ","Публикация в проект без повторного запроса",0xffff929d,0x334d273e,0x665e3046,0x99a55364);

    final String label,detail;
    final int color,fill,selectedFill,stroke;
    ChatWorkMode(String label,String detail,int color,int fill,int selectedFill,int stroke){
        this.label=label;this.detail=detail;this.color=color;this.fill=fill;this.selectedFill=selectedFill;this.stroke=stroke;
    }

    /** Non-secret identity of the exact chat/project/account/branch binding. */
    static String scope(String chat,String project,long account,String repository,String branch,String session,boolean enabled){
        if(chat==null||chat.isEmpty()||project==null||project.isEmpty())return "";
        StringBuilder key=new StringBuilder();
        for(String part:new String[]{chat,project,Long.toString(account),repository.toLowerCase(java.util.Locale.ROOT),branch,session,Boolean.toString(enabled)})
            key.append(part.length()).append(':').append(part);
        return key.toString();
    }

    /** Main-thread, chat-local grant. Revocation is monotonic across queued turns. */
    static final class Session {
        private ChatWorkMode current=ASK;
        private long generation;
        private String scope="";
        ChatWorkMode current(){return current;}
        long grant(){return current==FULL?generation:0;}
        void select(ChatWorkMode mode){
            if(mode!=current){generation++;current=mode;}
        }
        void reset(){select(ASK);}
        void restore(String currentScope,String savedScope){
            if(!scope.equals(currentScope)){
                reset();scope=currentScope;
            }
            select(!scope.isEmpty()&&scope.equals(savedScope)?FULL:ASK);
        }
        boolean allowsAutomaticPublish(long grant,String repository,String branch,String destination,String targetBranch){
            return current==FULL&&grant>0&&grant==generation
                &&repository!=null&&!repository.isEmpty()&&branch!=null&&!branch.isEmpty()
                &&repository.equalsIgnoreCase(destination)&&branch.equals(targetBranch);
        }
    }
}
