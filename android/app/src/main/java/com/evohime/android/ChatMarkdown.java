package com.evohime.android;

import java.util.ArrayList;
import java.util.List;
import org.commonmark.node.*;
import org.commonmark.parser.Parser;

/** CommonMark projection to selectable text and styling ranges; no HTML execution. */
final class ChatMarkdown {
    enum Style { BOLD, ITALIC, HEADING, CODE, CODE_BLOCK, QUOTE, LINK }
    static final class Range {
        final Style style;final int start,end;
        Range(Style style,int start,int end){this.style=style;this.start=start;this.end=end;}
    }
    static final class DocumentText {
        final String text;final List<Range> ranges;
        DocumentText(String text,List<Range> ranges){this.text=text;this.ranges=ranges;}
    }
    private static final Parser PARSER=Parser.builder().build();
    private final StringBuilder out=new StringBuilder();
    private final ArrayList<Range> ranges=new ArrayList<>();
    static DocumentText parse(String source){
        ChatMarkdown renderer=new ChatMarkdown();
        Node root=PARSER.parse(source);
        for(Node n=root.getFirstChild();n!=null;n=n.getNext())renderer.block(n,0);
        return new DocumentText(renderer.out.toString(),renderer.ranges);
    }
    private void gap(int count){
        if(out.length()==0)return;
        int trailing=0;for(int i=out.length()-1;i>=0&&out.charAt(i)=='\n';i--)trailing++;
        while(trailing++<count)out.append('\n');
    }
    private void mark(Style style,int start){if(out.length()>start)ranges.add(new Range(style,start,out.length()));}
    private void indent(int depth){for(int i=0;i<Math.min(depth,8);i++)out.append("    ");}
    private void block(Node n,int depth){
        gap(2);int start=out.length();
        if(n instanceof Heading){inlineChildren(n);mark(Style.HEADING,start);}
        else if(n instanceof Paragraph)inlineChildren(n);
        else if(n instanceof BulletList||n instanceof OrderedList)list(n,depth);
        else if(n instanceof FencedCodeBlock)code(((FencedCodeBlock)n).getLiteral());
        else if(n instanceof IndentedCodeBlock)code(((IndentedCodeBlock)n).getLiteral());
        else if(n instanceof BlockQuote){out.append("│ ");for(Node c=n.getFirstChild();c!=null;c=c.getNext()){if(c instanceof Paragraph)inlineChildren(c);else block(c,depth+1);if(c.getNext()!=null)gap(1);}mark(Style.QUOTE,start);}
        else if(n instanceof ThematicBreak)out.append("──────────");
        else if(n instanceof HtmlBlock)out.append(((HtmlBlock)n).getLiteral());
        else inlineChildren(n);
    }
    private void list(Node n,int depth){
        int number=n instanceof OrderedList?((OrderedList)n).getStartNumber():1;
        for(Node item=n.getFirstChild();item!=null;item=item.getNext()){
            if(item!=n.getFirstChild())gap(1);
            indent(depth);out.append(n instanceof OrderedList?Integer.toString(number++)+". ":"• ");
            boolean first=true;
            for(Node child=item.getFirstChild();child!=null;child=child.getNext()){
                if(child instanceof Paragraph){if(!first){gap(1);indent(depth+1);}inlineChildren(child);}
                else if(child instanceof BulletList||child instanceof OrderedList){gap(1);list(child,depth+1);}
                else {gap(1);block(child,depth+1);}
                first=false;
            }
        }
    }
    private void code(String value){
        int start=out.length();out.append(value.endsWith("\n")?value.substring(0,value.length()-1):value);mark(Style.CODE_BLOCK,start);
    }
    private void inlineChildren(Node node){for(Node n=node.getFirstChild();n!=null;n=n.getNext())inline(n);}
    private void inline(Node n){
        int start=out.length();
        if(n instanceof Text)out.append(((Text)n).getLiteral());
        else if(n instanceof StrongEmphasis){inlineChildren(n);mark(Style.BOLD,start);}
        else if(n instanceof Emphasis){inlineChildren(n);mark(Style.ITALIC,start);}
        else if(n instanceof Code){out.append(((Code)n).getLiteral());mark(Style.CODE,start);}
        else if(n instanceof SoftLineBreak||n instanceof HardLineBreak)out.append('\n');
        else if(n instanceof Link){inlineChildren(n);mark(Style.LINK,start);}
        else if(n instanceof HtmlInline)out.append(((HtmlInline)n).getLiteral());
        else inlineChildren(n);
    }
}
