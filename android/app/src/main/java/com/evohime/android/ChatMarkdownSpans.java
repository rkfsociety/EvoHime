package com.evohime.android;

import android.graphics.Typeface;
import android.text.SpannableString;
import android.text.Spanned;
import android.text.style.BackgroundColorSpan;
import android.text.style.ForegroundColorSpan;
import android.text.style.RelativeSizeSpan;
import android.text.style.StyleSpan;
import android.text.style.TypefaceSpan;
import android.text.style.UnderlineSpan;

/** Android-only presentation of the pure Markdown projection. */
final class ChatMarkdownSpans {
    private ChatMarkdownSpans(){}
    static CharSequence format(String source){
        ChatMarkdown.DocumentText document=ChatMarkdown.parse(source);
        SpannableString text=new SpannableString(document.text);
        for(ChatMarkdown.Range r:document.ranges){
            switch(r.style){
                case BOLD: span(text,r,new StyleSpan(Typeface.BOLD));break;
                case ITALIC: span(text,r,new StyleSpan(Typeface.ITALIC));break;
                case HEADING:
                    span(text,r,new StyleSpan(Typeface.BOLD));span(text,r,new RelativeSizeSpan(1.18f));break;
                case CODE:
                case CODE_BLOCK:
                    span(text,r,new TypefaceSpan("monospace"));span(text,r,new BackgroundColorSpan(0xff11192c));
                    span(text,r,new ForegroundColorSpan(0xffb7eaff));span(text,r,new RelativeSizeSpan(.90f));break;
                case QUOTE: span(text,r,new ForegroundColorSpan(0xffb7c5ed));break;
                case LINK:
                    span(text,r,new ForegroundColorSpan(0xff94eeff));span(text,r,new UnderlineSpan());break;
            }
        }
        return text;
    }
    private static void span(SpannableString text,ChatMarkdown.Range range,Object value){
        text.setSpan(value,range.start,range.end,Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
    }
}
