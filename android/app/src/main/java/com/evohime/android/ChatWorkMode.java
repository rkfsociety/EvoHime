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

    /** Main-thread, chat-local grant. Revocation is monotonic across queued turns. */
    static final class Session {
        private ChatWorkMode current=ASK;
        private long generation;
        ChatWorkMode current(){return current;}
        long grant(){return current==FULL?generation:0;}
        void select(ChatWorkMode mode){
            if(mode!=current){generation++;current=mode;}
        }
        void reset(){select(ASK);}
        boolean allowsAutomaticPublish(long grant,String repository,String branch,String destination,String targetBranch){
            return current==FULL&&grant>0&&grant==generation
                &&repository!=null&&!repository.isEmpty()&&branch!=null&&!branch.isEmpty()
                &&repository.equalsIgnoreCase(destination)&&branch.equals(targetBranch);
        }
    }
}
