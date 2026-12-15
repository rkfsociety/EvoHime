package com.evohime.android;

import android.content.Context;
import android.graphics.drawable.GradientDrawable;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.TextView;

/** Compact Liquid Glass surface: details are collapsed by default. */
final class ChatActivityPanel extends LinearLayout {
    private final ChatActivityTrace trace=new ChatActivityTrace();
    private final TextView summary,details;
    private final ProgressBar busy;
    private final long started=SystemClock.elapsedRealtime();
    private long stopped,restoredSeconds=-1;
    private int restoredCalls=-1;
    private String restoredState="",usageText="",usageWarning="";
    private boolean expanded;
    private final Runnable tick=new Runnable(){public void run(){
        updateHeader();if(!trace.finished()&&isAttachedToWindow())postDelayed(this,1000);
    }};
    ChatActivityPanel(Context context){
        super(context);setOrientation(VERTICAL);setPadding(dp(12),dp(4),dp(12),dp(4));
        GradientDrawable bg=new GradientDrawable();bg.setColor(0x40293751);bg.setStroke(dp(1),0x55465775);bg.setCornerRadius(dp(14));setBackground(bg);
        LinearLayout header=new LinearLayout(context);header.setGravity(Gravity.CENTER_VERTICAL);header.setMinimumHeight(dp(48));
        busy=new ProgressBar(context,null,android.R.attr.progressBarStyleSmall);
        busy.setIndeterminateTintList(android.content.res.ColorStateList.valueOf(0xff91d8ee));
        LinearLayout.LayoutParams icon=new LinearLayout.LayoutParams(dp(16),dp(16));icon.rightMargin=dp(10);header.addView(busy,icon);
        summary=new TextView(context);summary.setTextSize(13);summary.setTextColor(0xffd5e0f5);summary.setMaxLines(8);
        header.addView(summary,new LinearLayout.LayoutParams(0,-2,1));addView(header,new LayoutParams(-1,-2));
        details=new TextView(context);details.setTextColor(0xffaebed8);details.setTextSize(13);details.setLineSpacing(dp(2),1.1f);details.setPadding(0,dp(6),0,dp(12));details.setTextIsSelectable(true);details.setVisibility(GONE);addView(details,new LayoutParams(-1,-2));
        header.setOnClickListener(v->{expanded=!expanded;refresh();});refresh();
    }
    private int dp(int value){return Math.round(value*getResources().getDisplayMetrics().density);}
    void accept(String kind,String detail){
        if("usage_total".equals(kind)){try{usageText=ChatUsageText.format(new org.json.JSONObject(detail));}catch(org.json.JSONException ignored){}}
        else if("usage_warning".equals(kind))usageWarning=detail;
        else trace.accept(kind,detail);
        refresh();
    }
    void finish(boolean success){trace.finish(success);stopped=SystemClock.elapsedRealtime();removeCallbacks(tick);refresh();}
    void restore(org.json.JSONObject data){
        org.json.JSONArray steps=data.optJSONArray("steps");
        if(steps!=null)for(int i=0;i<steps.length();i++){
            org.json.JSONObject step=steps.optJSONObject(i);if(step!=null)trace.accept(step.optString("kind"),step.optString("detail"));
        }
        org.json.JSONObject usage=data.optJSONObject("usage");if(usage!=null)usageText=ChatUsageText.format(usage);
        String state=data.optString("state");
        restoredSeconds=Math.max(0,data.optLong("seconds"));restoredCalls=Math.max(0,data.optInt("calls"));
        restoredState=state.equals("cancelled")?"Отменено":state.equals("interrupted")?"Работа прервана":state.equals("failed")?"Ошибка выполнения":"";
        if(state.equals("partial"))trace.accept("partial","");
        if(state.equals("prepared"))trace.accept("prepared","");
        finish(state.equals("completed")||state.equals("partial")||state.equals("prepared"));
    }
    private void updateHeader(){
        long seconds=restoredSeconds>=0?restoredSeconds:((stopped==0?SystemClock.elapsedRealtime():stopped)-started)/1000;
        String time=seconds<60?seconds+" с":(seconds/60)+" мин "+(seconds%60)+" с";
        int calls=restoredCalls>=0?restoredCalls:trace.calls();
        String count=" · Инструменты: "+calls;
        String current=restoredState.isEmpty()?trace.current():restoredState;
        summary.setText(current+"\n"+time+count+(expanded?"   ▴":"   ▾")+(usageText.isEmpty()?"":"\n"+usageText)+(usageWarning.isEmpty()?"":"\n"+usageWarning));
        summary.setTextColor(trace.failed()?0xffe6aaa8:trace.limited()?0xffffc38a:0xffd5e0f5);
        summary.setContentDescription(current+", "+time+count+(expanded?", свернуть подробности":", раскрыть подробности"));
        busy.setVisibility(trace.finished()?View.GONE:View.VISIBLE);
    }
    private void refresh(){
        updateHeader();details.setVisibility(expanded?VISIBLE:GONE);
        if(expanded)details.setText(trace.rows().isEmpty()?"Модель пока не вернула подробности.":android.text.TextUtils.join("\n\n",trace.rows()));
    }
    @Override protected void onAttachedToWindow(){super.onAttachedToWindow();removeCallbacks(tick);if(!trace.finished())post(tick);}
    @Override protected void onDetachedFromWindow(){removeCallbacks(tick);super.onDetachedFromWindow();}
}
