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
    private long stopped;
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
        summary=new TextView(context);summary.setTextSize(13);summary.setTextColor(0xffd5e0f5);summary.setMaxLines(3);
        header.addView(summary,new LinearLayout.LayoutParams(0,-2,1));addView(header,new LayoutParams(-1,-2));
        details=new TextView(context);details.setTextColor(0xffaebed8);details.setTextSize(13);details.setLineSpacing(dp(2),1.1f);details.setPadding(0,dp(6),0,dp(12));details.setTextIsSelectable(true);details.setVisibility(GONE);addView(details,new LayoutParams(-1,-2));
        header.setOnClickListener(v->{expanded=!expanded;refresh();});refresh();
    }
    private int dp(int value){return Math.round(value*getResources().getDisplayMetrics().density);}
    void accept(String kind,String detail){trace.accept(kind,detail);refresh();}
    void finish(boolean success){trace.finish(success);stopped=SystemClock.elapsedRealtime();removeCallbacks(tick);refresh();}
    private void updateHeader(){
        long seconds=((stopped==0?SystemClock.elapsedRealtime():stopped)-started)/1000;
        String time=seconds<60?seconds+" с":(seconds/60)+" мин "+(seconds%60)+" с";
        String count=trace.calls()==0?"":" · Вызовов: "+trace.calls();
        summary.setText(trace.current()+"\n"+time+count+(expanded?"   ▴":"   ▾"));
        summary.setTextColor(trace.failed()?0xffe6aaa8:trace.limited()?0xffffc38a:0xffd5e0f5);
        summary.setContentDescription(trace.current()+", "+time+count+(expanded?", свернуть подробности":", раскрыть подробности"));
        busy.setVisibility(trace.finished()?View.GONE:View.VISIBLE);
    }
    private void refresh(){
        updateHeader();details.setVisibility(expanded?VISIBLE:GONE);
        if(expanded)details.setText(trace.rows().isEmpty()?"Модель пока не вернула подробности.":android.text.TextUtils.join("\n\n",trace.rows()));
    }
    @Override protected void onAttachedToWindow(){super.onAttachedToWindow();removeCallbacks(tick);if(!trace.finished())post(tick);}
    @Override protected void onDetachedFromWindow(){removeCallbacks(tick);super.onDetachedFromWindow();}
}
